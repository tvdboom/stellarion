use super::*;
use bevy::math::Vec2;
use rand::rngs::StdRng;
use rand::SeedableRng;
use strum::IntoEnumIterator;

use crate::core::combat::report::{MissionReport, Side};
use crate::core::constants::{MIN_SPY_PROBES, ORBITAL_RAILGUN_FIRE_ENERGY_COST};
use crate::core::energy::EnergyGrid;
use crate::core::map::asteroids::recycler_asteroid_targets;
use crate::core::map::planet::SolarBand;
use crate::core::missions::BombingRaid;
use crate::core::orders::OrderError;
use crate::core::units::defense::Defense;
use crate::core::units::fauna::{encounter_threat, encounter_threat_budget, SpaceFauna};
use crate::core::units::ships::Ship;
use crate::core::units::Combat;
use crate::test_support::empty_report;

#[path = "spy_missions.rs"]
mod spy_missions;

#[path = "raid_missions.rs"]
mod raid_missions;

#[path = "operations.rs"]
mod operations;

#[path = "terraforming.rs"]
mod terraforming;

#[path = "senate.rs"]
mod senate;

#[path = "battle_plan_orders.rs"]
mod battle_plan_orders;

#[test]
fn colonial_withdrawal_orders_enforce_ownership_levels_and_home_restriction() {
    let mut model = started_model(2);
    let home = model.players[0].home_planet;
    let colony = model
        .map
        .planets
        .iter()
        .find(|world| !world.is_moon() && world.owned.is_none())
        .unwrap()
        .id;
    model.map.get_mut(colony).colonize(1);
    for level in 1..=5 {
        model
            .map
            .get_mut(colony)
            .army
            .insert(Unit::Building(Building::ColonialAdministration), level);
        for withdrawal in FleetWithdrawal::ALL {
            let command = TurnCommand::SetFleetWithdrawal {
                planet_id: colony,
                withdrawal,
            };
            let projected = preview_commands(&model, 1, &[command]);
            assert_eq!(projected.is_ok(), level >= withdrawal.minimum_level());
            assert!(apply_fleet_withdrawal(&mut model, 2, colony, withdrawal).is_err());
        }
    }
    assert!(apply_fleet_withdrawal(&mut model, 1, home, FleetWithdrawal::Off).is_err());
    model.players[0].resources = Resources::new(50_000, 50_000, 50_000);
    assert_eq!(
        purchase_limit(
            &model.players[0],
            model.map.get(home),
            Unit::Building(Building::ColonialAdministration),
            3,
            Default::default()
        ),
        Err(OrderError::ColonialAdministration)
    );
    model.map.get_mut(colony).army.remove(&Unit::Building(Building::ColonialAdministration));
    assert_eq!(
        purchase_limit(
            &model.players[0],
            model.map.get(colony),
            Unit::Building(Building::ColonialAdministration),
            3,
            Default::default()
        ),
        Ok(1)
    );
    let moon = model.map.moons()[0].id;
    model.map.get_mut(moon).controlled = Some(1);
    assert!(purchase_limit(
        &model.players[0],
        model.map.get(moon),
        Unit::Building(Building::ColonialAdministration),
        3,
        Default::default()
    )
    .is_err());
}

fn withdrawing_colony_model(distance_au: f32) -> (GameModel, usize, usize, Army) {
    let mut model = started_model(2);
    let home = model.players[0].home_planet;
    let enemy_home = model.players[1].home_planet;
    let colony = model
        .map
        .planets
        .iter()
        .find(|world| !world.is_moon() && world.owned.is_none())
        .unwrap()
        .id;
    let home_position = model.map.get(home).position;
    let ships = Army::from([(Unit::Ship(Ship::LightFighter), 20), (Unit::colony_ship(), 1)]);
    let planet = model.map.get_mut(colony);
    planet.colonize(1);
    planet.position = home_position + Vec2::X * Planet::SIZE * distance_au;
    planet.army = ships.clone().into();
    planet.army.insert(Unit::Building(Building::ColonialAdministration), 5);
    planet.fleet_withdrawal = FleetWithdrawal::Immediate;
    let mut attack = Mission::new_with_id(
        7,
        model.turn as usize,
        2,
        model.map.get(enemy_home),
        model.map.get(colony),
        Icon::Attack,
        Army::from([(Unit::war_sun(), 2)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    attack.position = model.map.get(colony).position;
    model.missions.push(attack);
    (model, home, colony, ships)
}

#[test]
fn colonial_withdrawal_creates_one_normal_deploy_and_survives_save_reload() {
    let (mut model, home, colony, ships) = withdrawing_colony_model(7.);
    let mut repeated = model.clone();
    empty_turn(&mut model);
    empty_turn(&mut repeated);
    assert_eq!(serde_json::to_value(&model).unwrap(), serde_json::to_value(&repeated).unwrap());
    assert_eq!(model.missions.len(), 1);
    let flight = &model.missions[0];
    assert_eq!(flight.owner, 1);
    assert_eq!(flight.origin, colony);
    assert_eq!(flight.destination, home);
    assert_eq!(flight.objective, Icon::Deploy);
    assert_eq!(flight.return_objective, None);
    assert!(!flight.jump_gate);
    assert_eq!(flight.travel_turns, 1);
    assert_eq!(flight.send as u64, model.turn - 1);
    assert_ne!(flight.position, model.map.get(colony).position);
    assert_eq!(flight.army, ships);
    let fresh_departure = Mission::new_with_id(
        100,
        model.turn as usize,
        1,
        model.map.get(colony),
        model.map.get(home),
        Icon::Deploy,
        ships.clone(),
        BombingRaid::None,
        false,
        false,
        None,
    );
    assert_eq!(fresh_departure.turns_to_destination(&model.map), 3);
    assert_eq!(flight.turns_to_destination(&model.map), 2);
    assert_eq!(flight.is_seen_by_phalanx(&model.map, &model.players[1]), None);
    assert_eq!(flight.is_seen_by_radar(&model.map, &model.players[1]), None);
    let mut scanned_map = model.map.clone();
    let moon = scanned_map.moons()[0].id;
    scanned_map.get_mut(moon).controlled = Some(2);
    scanned_map.get_mut(moon).position = flight.position;
    scanned_map.get_mut(moon).army.insert(Unit::Building(Building::OrbitalRadar), 5);
    assert_eq!(flight.is_seen_by_radar(&scanned_map, &model.players[1]), Some(5));
    assert_eq!(model.map.get(colony).army.amount(&Unit::Ship(Ship::LightFighter)), 0);
    assert_eq!(model.map.get(colony).controlled, Some(2));
    assert_eq!(model.map.get(colony).fleet_withdrawal, FleetWithdrawal::Off);
    let report = model.players[0].reports.last().unwrap();
    assert_eq!(report.escaped_defenders(&Unit::Ship(Ship::LightFighter)), 20);
    let saved = PersistedGame::new(model).to_json().unwrap();
    let mut model = PersistedGame::from_json(saved).unwrap().state;
    for _ in 0..10 {
        if model.missions.is_empty() {
            break;
        }
        empty_turn(&mut model);
    }
    assert!(model.missions.is_empty());
    assert_eq!(model.map.get(home).army.amount(&Unit::Ship(Ship::LightFighter)), 20);
    assert_eq!(model.map.get(home).army.amount(&Unit::colony_ship()), 1);
}

#[test]
fn lone_colony_ship_withdraws_as_a_mission_without_combat_playback() {
    let (mut model, home, colony, _) = withdrawing_colony_model(7.);
    model.map.get_mut(colony).army = Army::from([
        (Unit::colony_ship(), 1),
        (Unit::Building(Building::ColonialAdministration), 5),
    ])
    .into();

    empty_turn(&mut model);

    assert_eq!(model.missions.len(), 1);
    let flight = &model.missions[0];
    assert_eq!((flight.owner, flight.origin, flight.destination), (1, colony, home));
    assert_eq!(flight.objective, Icon::Deploy);
    assert_eq!(flight.army, Army::from([(Unit::colony_ship(), 1)]));
    let report =
        model.players.iter().find(|player| player.id == 1).unwrap().reports.last().unwrap();
    assert!(!report.has_combat_playback());
}

#[test]
fn one_turn_colonial_withdrawal_docks_at_home_in_the_battle_turn() {
    let (mut model, home, colony, ships) = withdrawing_colony_model(2.);
    empty_turn(&mut model);
    assert!(model.missions.is_empty());
    assert_eq!(
        model.map.get(home).army.amount(&Unit::Ship(Ship::LightFighter)),
        ships.amount(&Unit::Ship(Ship::LightFighter))
    );
    assert_eq!(model.map.get(home).army.amount(&Unit::colony_ship()), 1);
    assert_eq!(model.map.get(colony).army.amount(&Unit::Ship(Ship::LightFighter)), 0);
    assert!(model.players[0]
        .reports
        .iter()
        .any(|report| report.escaped_defenders(&Unit::Ship(Ship::LightFighter)) == 20));
    model.validate().unwrap();
}

#[test]
fn colonial_withdrawal_sends_each_protecting_fleet_to_its_commanders_homeworld() {
    let mut model = started_model(4);
    let homes = model
        .players
        .iter()
        .map(|player| (player.id, player.home_planet))
        .collect::<BTreeMap<_, _>>();
    let colony = model
        .map
        .planets
        .iter()
        .find(|world| !world.is_moon() && world.owned.is_none())
        .unwrap()
        .id;
    let fighter = Unit::Ship(Ship::LightFighter);
    let cruiser = Unit::Ship(Ship::Cruiser);
    let bomber = Unit::Ship(Ship::Bomber);
    let fleets = [(1, fighter, 2), (2, cruiser, 3), (3, bomber, 4)];
    let initial_home_counts = fleets
        .iter()
        .map(|(owner, unit, _)| (*owner, model.map.get(homes[owner]).army.amount(unit)))
        .collect::<BTreeMap<_, _>>();
    let planet = model.map.get_mut(colony);
    planet.colonize(1);
    planet.army.insert(fighter, 2);
    planet.army.insert(Unit::Building(Building::ColonialAdministration), 5);
    planet.protection_permissions.extend([2, 3]);
    planet.army.dock_protector(2, Army::from([(cruiser, 3)]));
    planet.army.dock_protector(3, Army::from([(bomber, 4)]));
    planet.fleet_withdrawal = FleetWithdrawal::Immediate;
    let mut attack = Mission::new_with_id(
        99,
        model.turn as usize,
        4,
        model.map.get(homes[&4]),
        model.map.get(colony),
        Icon::Attack,
        Army::from([(Unit::war_sun(), 2)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    attack.position = model.map.get(colony).position;
    model.missions.push(attack);

    empty_turn(&mut model);

    let report =
        model.player(1).unwrap().reports.iter().find(|report| report.mission.id == 99).unwrap();
    let retreat = report.combat_report.as_ref().unwrap().defender_retreat.as_ref().unwrap();
    for (owner, unit, count) in fleets {
        assert_eq!(retreat.fleets[&owner].home_planet, homes[&owner]);
        assert_eq!(retreat.fleets[&owner].ships.amount(&unit), count);
        let returning = model.missions.iter().find(|mission| {
            mission.owner == owner && mission.origin == colony && mission.objective == Icon::Deploy
        });
        if let Some(returning) = returning {
            assert_eq!(returning.destination, homes[&owner]);
            assert_eq!(returning.army.amount(&unit), count);
        } else {
            assert_eq!(
                model.map.get(homes[&owner]).army.amount(&unit),
                initial_home_counts[&owner] + count
            );
        }
    }
    assert_eq!(model.map.get(colony).army.amount(&fighter), 0);
    assert!(model.map.get(colony).army.protector(2).is_none());
    assert!(model.map.get(colony).army.protector(3).is_none());
    model.validate().unwrap();
}

#[test]
fn world_acquisition_order_survives_reinforcement_colonization_and_resume() {
    let mut model = started_model(2);
    let home = model.players[0].home_planet;
    let first = model.map.moons()[0].id;
    let second = model
        .map
        .planets
        .iter()
        .rev()
        .find(|planet| !planet.is_moon() && planet.controlled.is_none())
        .unwrap()
        .id;
    for (index, (destination, objective)) in
        [(first, Icon::Attack), (second, Icon::Colonize), (first, Icon::Deploy)]
            .into_iter()
            .enumerate()
    {
        let target = model.map.get_mut(destination);
        if index < 2 {
            target.army.clear();
        }
        let army = Army::from([(Unit::Ship(Ship::LightFighter), 1), (Unit::colony_ship(), 1)]);
        let mut mission = Mission::new_with_id(
            index as u64 + 1,
            model.turn as usize,
            1,
            model.map.get(home),
            model.map.get(destination),
            objective,
            army,
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = model.map.get(destination).position;
        model.missions.push(mission);
        empty_turn(&mut model);
    }
    assert_eq!(model.map.get(first).controlled, Some(1));
    assert_eq!(model.map.get(second).owned, Some(1));
    assert_eq!(model.players[0].world_acquisition_order, vec![home, first, second]);
    // Moving between the owned and controlled groups preserves first acquisition.
    model.map.get_mut(second).abandon();
    model.map.get_mut(second).army.insert(Unit::colony_ship(), 1);
    apply_colonize(&mut model, 1, second).unwrap();
    model.players[0].reports.clear();
    let loaded = PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap()).unwrap();
    assert_eq!(loaded.state.players[0].world_acquisition_order, vec![home, first, second]);
}

#[test]
fn invalid_world_acquisition_histories_are_rejected() {
    let model = started_model(2);
    let home = model.players[0].home_planet;
    for history in [vec![], vec![home, home], vec![home, usize::MAX]] {
        let mut invalid = model.clone();
        invalid.players[0].world_acquisition_order = history;
        assert!(invalid.validate().is_err());
    }
}

/// Creates and starts a deterministic model for unit tests.
fn started_model(player_count: u8) -> GameModel {
    let mut model = GameModel::new(
        [player_count; 32],
        GameRules {
            player_count,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    model
}

#[test]
fn independent_population_setting_marks_only_unclaimed_planets_for_first_contact() {
    for enabled in [false, true] {
        let model = GameModel::new(
            [81; 32],
            GameRules {
                independent_populations: enabled,
                ..GameRules::default()
            },
        )
        .unwrap();
        for planet in &model.map.planets {
            let expected = if enabled && !planet.is_moon() && planet.owned.is_none() {
                IndependentPopulation::Unrevealed
            } else {
                IndependentPopulation::Empty
            };
            assert_eq!(planet.independent_population, expected);
        }
        model.validate().unwrap();
    }
}

#[test]
fn first_contact_roll_is_fixed_and_uses_the_configured_eighty_percent_chance() {
    let mut empty = 0;
    let mut inhabited = 0;
    for seed in 0..1_000_u64 {
        let mut planet_rng = StdRng::seed_from_u64(seed ^ 0x5EED);
        let mut planet = Planet::new_with_rng(
            4,
            "First Contact".to_owned(),
            Vec2::ZERO,
            false,
            1.0,
            &mut planet_rng,
        );
        planet.independent_population = IndependentPopulation::Unrevealed;
        let mut contact_rng = StdRng::seed_from_u64(seed);
        reveal_independent_population(11, Icon::Spy, &mut planet, &mut contact_rng);
        match planet.independent_population {
            IndependentPopulation::Empty => empty += 1,
            IndependentPopulation::Inhabited => {
                inhabited += 1;
                assert!(independent_population_army_is_valid(planet.army.controller()));
            },
            IndependentPopulation::Unrevealed => panic!("first contact was not resolved"),
        }

        let fixed_state = planet.independent_population;
        let fixed_army = planet.army.clone();
        let mut later_rng = StdRng::seed_from_u64(seed.wrapping_add(10_000));
        reveal_independent_population(100, Icon::Attack, &mut planet, &mut later_rng);
        assert_eq!(planet.independent_population, fixed_state);
        assert_eq!(planet.army, fixed_army);
    }
    assert!((170..=230).contains(&empty), "unexpected empty count: {empty}");
    assert_eq!(empty + inhabited, 1_000);
}

#[test]
fn independent_formations_scale_but_never_exceed_cruisers_or_gauss_cannons() {
    let mut early_strength = 0_u128;
    let mut late_strength = 0_u128;
    let mut saw_cruiser = false;
    let mut saw_gauss = false;
    for seed in 0..256_u64 {
        let mut early_rng = StdRng::seed_from_u64(seed);
        let early = independent_population_garrison(1, &mut early_rng);
        let mut late_rng = StdRng::seed_from_u64(seed);
        let late = independent_population_garrison(30, &mut late_rng);
        assert!(independent_population_army_is_valid(&early));
        assert!(independent_population_army_is_valid(&late));
        for army in [&early, &late] {
            for building in [
                Building::MetalMine,
                Building::CrystalMine,
                Building::DeuteriumSynthesizer,
                Building::Reactor,
            ] {
                assert_eq!(army.amount(&Unit::Building(building)), 1);
            }
        }
        assert_eq!(early.amount(&Unit::Ship(Ship::Cruiser)), 0);
        assert_eq!(early.amount(&Unit::Defense(Defense::GaussCannon)), 0);
        saw_cruiser |= late.amount(&Unit::Ship(Ship::Cruiser)) > 0;
        saw_gauss |= late.amount(&Unit::Defense(Defense::GaussCannon)) > 0;
        early_strength += early.total_production() as u128;
        late_strength += late.total_production() as u128;
    }
    assert!(saw_cruiser && saw_gauss);
    assert!(late_strength > early_strength * 2);
}

#[test]
fn conquering_an_independent_population_consumes_the_colony_ship_and_keeps_basic_mines() {
    let mut model = started_model(2);
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let basic_buildings = [
        Building::MetalMine,
        Building::CrystalMine,
        Building::DeuteriumSynthesizer,
        Building::Reactor,
    ];
    let target_position = model.map.get(target).position;
    let planet = model.map.get_mut(target);
    planet.independent_population = IndependentPopulation::Inhabited;
    planet.army = basic_buildings
        .into_iter()
        .map(|building| (Unit::Building(building), 1))
        .chain([(Unit::Ship(Ship::LightFighter), 1)])
        .collect::<Army>()
        .into();
    let mut mission = Mission::new_with_id(
        81,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(target),
        Icon::Colonize,
        Army::from([(Unit::war_sun(), 8), (Unit::colony_ship(), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.position = target_position;
    model.missions.push(mission);
    assert!(independent_population_army_is_valid(model.map.get(target).army.controller()));
    model.validate().unwrap();

    empty_turn(&mut model);

    let planet = model.map.get(target);
    assert_eq!((planet.owned, planet.controlled), (Some(owner), Some(owner)));
    assert_eq!(planet.independent_population, IndependentPopulation::Empty);
    assert_eq!(planet.army.amount(&Unit::colony_ship()), 0);
    for building in basic_buildings {
        assert_eq!(planet.army.amount(&Unit::Building(building)), 1);
    }
    let report = model.players[0].reports.last().unwrap();
    assert!(report.is_independent_population_encounter());
    assert_eq!(
        report.independent_population_name(),
        Some(format!("{} Population", report.planet.name))
    );
    assert!(report.planet_colonized);
    model.validate().unwrap();
}

#[test]
fn failed_attack_permanently_removes_independent_population_casualties() {
    let mut model = started_model(2);
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let initial_combat_units = 38;
    let target_position = model.map.get(target).position;
    let planet = model.map.get_mut(target);
    planet.independent_population = IndependentPopulation::Inhabited;
    planet.army = Army::from([
        (Unit::Building(Building::MetalMine), 1),
        (Unit::Building(Building::CrystalMine), 1),
        (Unit::Building(Building::DeuteriumSynthesizer), 1),
        (Unit::Building(Building::Reactor), 1),
        (Unit::Ship(Ship::Cruiser), 8),
        (Unit::Defense(Defense::RocketLauncher), 30),
    ])
    .into();
    let mut mission = Mission::new_with_id(
        82,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(target),
        Icon::Attack,
        Army::from([(Unit::Ship(Ship::Cruiser), 10)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.position = target_position;
    model.missions.push(mission);
    assert!(independent_population_army_is_valid(model.map.get(target).army.controller()));
    model.validate().unwrap();

    empty_turn(&mut model);

    let report = model.players[0].reports.last().unwrap();
    assert!(report.is_independent_population_encounter());
    assert_eq!(report.status(&model.players[0]), "defeat");
    assert!(report.can_see(&Side::Attacker, owner));
    assert!(!report.can_see(&Side::Defender, owner));
    assert_eq!(report.scout_probes, 0);
    let planet = model.map.get(target);
    let intelligence = model.players[0].last_info(planet, &model.missions).unwrap();
    assert!(intelligence.army.iter().all(|(_, count)| *count == 0));
    assert_eq!(planet.independent_population, IndependentPopulation::Inhabited);
    assert_eq!((planet.owned, planet.controlled), (None, None));
    let remaining_combat_units = planet
        .army
        .iter()
        .filter(|(unit, _)| !unit.is_building())
        .map(|(_, count)| *count)
        .sum::<usize>();
    assert!(remaining_combat_units > 0);
    assert!(remaining_combat_units < initial_combat_units);
    let remaining_army = planet.army.clone();

    let loaded = PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap()).unwrap();
    let persisted = loaded.state.map.get(target);
    assert_eq!(persisted.independent_population, IndependentPopulation::Inhabited);
    assert_eq!(persisted.army, remaining_army);
}

#[test]
fn space_fauna_are_shieldless_high_hull_combatants() {
    let fauna = SpaceFauna::iter().collect::<Vec<_>>();
    assert_eq!(fauna.len(), 16);
    let destroyer_shield = Unit::Ship(Ship::Destroyer).shield();
    for creature in fauna {
        assert_eq!(creature.shield(), 0);
        assert!(creature.hull() > creature.damage() * 2);
        assert!(creature.damage() > destroyer_shield * 2);
        assert!(creature.rapid_fire().is_empty());
    }
    let war_sun_shield = Unit::war_sun().shield();
    assert!(SpaceFauna::StarDragonWyrmling.damage() > war_sun_shield);
    assert!(SpaceFauna::SolarRoc.damage() > war_sun_shield * 3);
    assert!(SpaceFauna::ElderStarDragon.damage() > war_sun_shield * 5);

    let behemoth = SpaceFauna::NullstarBehemoth;
    let dreadnought = Unit::Ship(Ship::Dreadnought);
    let war_sun = Unit::war_sun();
    assert!(behemoth.damage() >= dreadnought.hull() + dreadnought.shield());
    assert!(behemoth.damage() < war_sun.hull() + war_sun.shield());
    assert!(behemoth.damage() * 2 >= war_sun.hull() + war_sun.shield());
}

#[test]
fn nullstar_behemoths_are_late_game_and_always_encountered_alone() {
    let behemoth = Unit::Fauna(SpaceFauna::NullstarBehemoth);
    let mut found = false;

    for turn in 1..=150 {
        for seed in 0..512_u64 {
            let (name, formation) = encounter_formation(turn, &mut StdRng::seed_from_u64(seed));
            if formation.contains_key(&behemoth) {
                assert!(turn >= 50, "Nullstar Behemoth appeared on turn {turn}");
                assert_eq!(name, "Behemoth");
                assert_eq!(formation, Army::from([(behemoth, 1)]));
                found = true;
            }
        }
    }

    assert!(found, "late-game encounter rolls never selected the Nullstar Behemoth");
}

#[test]
fn fauna_formations_include_adult_and_offspring_variants() {
    let pairs = [
        (SpaceFauna::VoidManta, SpaceFauna::VoidMantaCalf),
        (SpaceFauna::CrystalLeviathan, SpaceFauna::CrystalShardling),
        (SpaceFauna::StarKraken, SpaceFauna::StarKrakenSpawn),
        (SpaceFauna::NebulaGrazer, SpaceFauna::NebulaGrazerCalf),
        (SpaceFauna::ElderStarDragon, SpaceFauna::StarDragonWyrmling),
    ];
    let mut found = [false; 5];

    for turn in [5, 10, 17, 21, 50, 100] {
        for seed in 0..512 {
            let mut rng = StdRng::seed_from_u64(seed);
            let (_, army) = encounter_formation(turn, &mut rng);
            for (index, (adult, offspring)) in pairs.iter().enumerate() {
                found[index] |= army.get(&Unit::Fauna(*adult)).copied().unwrap_or(0) >= 1
                    && army.get(&Unit::Fauna(*offspring)).copied().unwrap_or(0) >= 2;
            }
        }
    }

    assert_eq!(found, [true; 5], "missing adult-and-offspring formation for {pairs:?}");

    let mut apex_found = [false; 2];
    for seed in 0..512 {
        let (_, army) = encounter_formation(50, &mut StdRng::seed_from_u64(seed));
        apex_found[0] |= army.contains_key(&Unit::Fauna(SpaceFauna::SolarRoc));
        apex_found[1] |= army.contains_key(&Unit::Fauna(SpaceFauna::ElderStarDragon));
    }
    assert!(apex_found.into_iter().all(|present| present));
}

#[test]
fn fauna_formations_stay_gentle_through_turn_four_then_grow_gradually() {
    fn combat_profile(army: &Army) -> (usize, usize) {
        army.iter().fold((0_usize, 0_usize), |(hull, damage), (unit, count)| {
            (
                hull.saturating_add(unit.hull().saturating_mul(*count)),
                damage.saturating_add(unit.damage().saturating_mul(*count)),
            )
        })
    }

    let light_fighter = Unit::Ship(Ship::LightFighter);
    let cruiser = Unit::Ship(Ship::Cruiser);
    for seed in 0..512_u64 {
        let (_, opening) = encounter_formation(1, &mut StdRng::seed_from_u64(seed));
        assert_eq!(opening.values().sum::<usize>(), 1);
        assert_eq!(combat_profile(&opening), (90, 25));
        assert!(combat_profile(&opening).0 < light_fighter.hull() * 2);

        for turn in 1..=4 {
            let (_, formation) = encounter_formation(turn, &mut StdRng::seed_from_u64(seed));
            let threat = formation.iter().fold(0_usize, |total, (unit, count)| {
                let Unit::Fauna(creature) = unit else {
                    panic!("encounter formation contained a non-fauna unit");
                };
                total + encounter_threat(*creature) * count
            });
            assert!(threat <= 5, "turn {turn}, seed {seed}: opening threat was {threat}");
            assert_eq!(formation.get(&Unit::Fauna(SpaceFauna::NebulaGrazer)), None);
        }

        let (_, turn_ten) = encounter_formation(10, &mut StdRng::seed_from_u64(seed));
        let turn_ten_profile = combat_profile(&turn_ten);
        assert!(
            turn_ten_profile.0 >= cruiser.hull() && turn_ten_profile.1 >= cruiser.damage(),
            "seed {seed}: expected turn-ten fauna to reach cruiser strength, got {turn_ten_profile:?}"
        );
    }
}

#[test]
fn fauna_formation_titles_use_compact_creature_and_group_names() {
    for turn in 1..=100 {
        for seed in 0..512_u64 {
            let (name, formation) = encounter_formation(turn, &mut StdRng::seed_from_u64(seed));
            assert!(
                name.len() <= 17 && name.split_whitespace().count() <= 2,
                "turn {turn}, seed {seed}: {name:?} is too long for a report header"
            );
            assert!(
                formation
                    .keys()
                    .any(|unit| name.split_whitespace().any(|word| word == unit.to_name())),
                "turn {turn}, seed {seed}: {name:?} does not identify a creature in the encounter"
            );
        }
    }
}

#[test]
fn fauna_formations_follow_the_opening_grace_period_and_late_game_cap() {
    for seed in 0..512_u64 {
        for turn in 1..=100 {
            let (_, formation) = encounter_formation(turn, &mut StdRng::seed_from_u64(seed));
            let actual_threat = formation.iter().fold(0_usize, |total, (unit, count)| {
                let Unit::Fauna(creature) = unit else {
                    panic!("encounter formation contained a non-fauna unit");
                };
                total.saturating_add(encounter_threat(*creature).saturating_mul(*count))
            });
            let target = encounter_threat_budget(turn);
            if formation.contains_key(&Unit::Fauna(SpaceFauna::NullstarBehemoth)) {
                assert_eq!(actual_threat, encounter_threat(SpaceFauna::NullstarBehemoth));
                assert!(actual_threat <= target);
            } else {
                assert_eq!(actual_threat, target);
            }
        }
    }

    assert_eq!(encounter_threat_budget(1), 2);
    assert_eq!(encounter_threat_budget(2), 3);
    assert_eq!(encounter_threat_budget(4), 5);
    for turn in 5..=15 {
        assert_eq!(encounter_threat_budget(turn) - encounter_threat_budget(turn - 1), 2);
    }
    assert_eq!(encounter_threat_budget(5), 7);
    assert_eq!(encounter_threat_budget(6), 9);
    assert_eq!(encounter_threat_budget(10), 17);
    assert_eq!(encounter_threat_budget(15), 27);
    assert_eq!(encounter_threat_budget(16), 27);
    assert_eq!(encounter_threat_budget(20), 29);
    assert_eq!(encounter_threat_budget(30), 35);
    assert_eq!(encounter_threat_budget(40), 41);
    assert_eq!(encounter_threat_budget(49), 46);
    assert_eq!(encounter_threat_budget(50), 47);
    assert_eq!(encounter_threat_budget(60), 51);
    assert_eq!(encounter_threat_budget(75), 57);
    assert_eq!(encounter_threat_budget(100), 67);
    assert_eq!(encounter_threat_budget(150), 67);
}

#[test]
fn fauna_encounters_roll_on_full_turns_between_launch_and_arrival() {
    let mut model = started_model(2);
    // The resolver accepts a direct percentage; 100 makes this scheduling test deterministic.
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(destination).position = origin_position + Vec2::X * Planet::SIZE * 40.0;
    let mut mission = Mission::new_with_id(
        91,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        Army::from([(Unit::war_sun(), 50)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.position = origin_position + Vec2::X * Planet::SIZE;
    model.missions.push(mission);
    let mut rng = StdRng::seed_from_u64(0xFA_u64);
    let first_turn = model.turn as usize;

    resolve_space_fauna_encounters(&mut model, first_turn, &mut rng);
    assert!(model.players[0].reports.is_empty(), "launch turn must be safe");

    model.missions[0].travel_turns = 1;
    resolve_space_fauna_encounters(&mut model, first_turn, &mut rng);
    assert!(model.missions[0].army.has_army());

    model.missions[0].travel_turns = 2;
    resolve_space_fauna_encounters(&mut model, first_turn + 1, &mut rng);
    assert!(model.missions[0].army.has_army());

    let reports = model.players[0]
        .reports
        .iter()
        .filter(|report| report.is_space_fauna_encounter())
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports.iter().map(|report| report.turn).collect::<Vec<_>>(),
        [first_turn, first_turn + 1]
    );
    assert!(reports.iter().all(|report| report.surviving_attacker.has_army()));

    let destination_position = model.map.get(destination).position;
    let mission = &mut model.missions[0];
    mission.position = destination_position - Vec2::X * Planet::SIZE;
    assert_eq!(mission.turns_to_destination(&model.map), 1);
    resolve_space_fauna_encounters(&mut model, first_turn + 2, &mut rng);
    assert_eq!(
        model.players[0].reports.iter().filter(|report| report.is_space_fauna_encounter()).count(),
        2,
        "arrival turn must be safe"
    );
}

#[test]
fn allied_contingent_fights_space_fauna_without_its_destination_allies() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let ally = model.players[1].id;
    let origin = model.players[0].home_planet;
    let ally_origin = model.players[1].home_planet;
    let destination = model
        .map
        .planets
        .iter()
        .find(|planet| planet.id != origin && planet.id != ally_origin && !planet.is_moon())
        .unwrap()
        .id;
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(destination).position = origin_position + Vec2::X * Planet::SIZE * 40.0;
    let owner_army = Army::from([(Unit::war_sun(), 50)]);
    let ally_army = Army::from([(Unit::Ship(Ship::LightFighter), 7)]);
    let mut mission = Mission::new_with_id(
        92,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        owner_army.clone(),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.position = origin_position + Vec2::X * Planet::SIZE;
    mission.travel_turns = 1;
    mission.joint_attack = Some(JointAttackMission {
        id: 77,
        leader: owner,
        arrival_turn: model.turn as usize + 5,
        attackers: BTreeMap::from([(owner, owner_army), (ally, ally_army)]),
        origins: BTreeMap::from([(owner, origin), (ally, ally_origin)]),
        ..Default::default()
    });
    model.missions.push(mission);

    let turn = model.turn as usize + 1;
    resolve_space_fauna_encounters(&mut model, turn, &mut StdRng::seed_from_u64(0x000A_11ED));

    let report = model.player(owner).unwrap().reports.last().unwrap();
    assert!(report.is_space_fauna_encounter());
    assert_eq!(report.attacker_players(), vec![owner]);
    assert!(report.mission.joint_attack.is_none());
    let traveling_attack = model.missions[0].joint_attack.as_ref().unwrap();
    assert_eq!(traveling_attack.attackers.keys().copied().collect::<Vec<_>>(), [owner, ally]);
}

#[test]
fn next_turn_arrival_has_no_fauna_encounter() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    let army = Army::from([(Unit::war_sun(), 50)]);
    let speed = Unit::war_sun().speed();
    model.map.get_mut(destination).position =
        origin_position + Vec2::X * Planet::SIZE * (speed * 2.0 + 1.4);
    let mission = Mission::new_with_id(
        93,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        army,
        BombingRaid::None,
        false,
        false,
        None,
    );
    assert_eq!(mission.turns_to_destination(&model.map), 2);
    model.missions.push(mission);

    let turn = model.turn as usize;
    let mut rng = StdRng::seed_from_u64(0x0FA2);
    resolve_space_fauna_encounters(&mut model, turn, &mut rng);
    assert!(model.players[0].reports.is_empty(), "launch turn must be safe");

    model.missions[0].advance(&model.map);
    assert_eq!(model.missions[0].turns_to_destination(&model.map), 1);
    resolve_space_fauna_encounters(&mut model, turn + 1, &mut rng);
    assert!(model.players[0].reports.is_empty(), "arrival turn must be safe");
}

#[test]
fn one_full_turn_between_launch_and_arrival_rolls_once() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    let army = Army::from([(Unit::war_sun(), 50)]);
    let speed = Unit::war_sun().speed();
    model.map.get_mut(destination).position =
        origin_position + Vec2::X * Planet::SIZE * (speed * 3.0 + 1.4);
    let mission = Mission::new_with_id(
        95,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        army,
        BombingRaid::None,
        false,
        false,
        None,
    );
    assert_eq!(mission.turns_to_destination(&model.map), 3);
    model.missions.push(mission);

    let turn = model.turn as usize;
    let mut rng = StdRng::seed_from_u64(0x0FA4);
    resolve_space_fauna_encounters(&mut model, turn, &mut rng);
    assert!(model.players[0].reports.is_empty(), "launch turn must be safe");

    model.missions[0].advance(&model.map);
    assert_eq!(model.missions[0].turns_to_destination(&model.map), 2);
    resolve_space_fauna_encounters(&mut model, turn + 1, &mut rng);
    assert_eq!(
        model.players[0].reports.iter().filter(|report| report.is_space_fauna_encounter()).count(),
        1
    );

    model.missions[0].advance(&model.map);
    assert_eq!(model.missions[0].turns_to_destination(&model.map), 1);
    resolve_space_fauna_encounters(&mut model, turn + 2, &mut rng);
    assert_eq!(
        model.players[0].reports.iter().filter(|report| report.is_space_fauna_encounter()).count(),
        1,
        "arrival turn must not roll again"
    );
}

#[test]
fn spy_probes_withdraw_after_one_fauna_round_and_continue() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(destination).position = origin_position + Vec2::X * Planet::SIZE * 40.0;
    let mut mission = Mission::new_with_id(
        92,
        model.turn as usize,
        owner,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Spy,
        Army::from([(Unit::probe(), 1_000)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.position = origin_position + Vec2::X * Planet::SIZE;
    mission.travel_turns = 1;
    model.missions.push(mission);

    let turn = model.turn as usize;
    resolve_space_fauna_encounters(&mut model, turn, &mut StdRng::seed_from_u64(0xBEEF));

    let report = model.players[0].reports.last().unwrap();
    assert!(report.is_space_fauna_encounter());
    assert!(!report.mission.combat_probes);
    assert!(report.scout_probes > 0);
    let combat = report.combat_report.as_ref().unwrap();
    assert_eq!(combat.rounds.len(), 1);
    let mission = &model.missions[0];
    assert_eq!(mission.id, 92);
    assert_eq!(mission.objective, Icon::Spy);
    assert_eq!(mission.army.amount(&Unit::probe()), report.scout_probes);
}

#[test]
fn deep_cover_and_missile_strikes_never_encounter_space_fauna() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(destination).position = origin_position + Vec2::X * Planet::SIZE * 40.0;

    for (id, objective, army, deep_cover) in [
        (93, Icon::Spy, Army::from([(Unit::probe(), 20)]), true),
        (94, Icon::MissileStrike, Army::from([(Unit::interplanetary_missile(), 20)]), false),
    ] {
        let mut mission = Mission::new_with_id(
            id,
            model.turn as usize,
            owner,
            model.map.get(origin),
            model.map.get(destination),
            objective,
            army,
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = origin_position + Vec2::X * Planet::SIZE;
        mission.travel_turns = 1;
        mission.deep_cover = deep_cover;
        model.missions.push(mission);
    }

    let turn = model.turn as usize;
    resolve_space_fauna_encounters(&mut model, turn, &mut StdRng::seed_from_u64(0x0FA3));

    assert!(model.players[0].reports.is_empty());
    assert_eq!(model.missions.len(), 2);
    assert!(model.missions.iter().any(|mission| mission.id == 93 && mission.deep_cover));
    assert!(model
        .missions
        .iter()
        .any(|mission| mission.id == 94 && mission.objective == Icon::MissileStrike));
}

#[test]
fn colony_ships_without_combat_escorts_always_lose_fauna_encounters() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 100;
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(destination).position = origin_position + Vec2::X * Planet::SIZE * 40.0;

    for (id, army) in [
        (96, Army::from([(Unit::colony_ship(), 1)])),
        (97, Army::from([(Unit::colony_ship(), 2), (Unit::probe(), 1_000)])),
    ] {
        let mut mission = Mission::new_with_id(
            id,
            model.turn as usize,
            owner,
            model.map.get(origin),
            model.map.get(destination),
            Icon::Colonize,
            army,
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = origin_position + Vec2::X * Planet::SIZE;
        mission.travel_turns = 1;
        model.missions.push(mission);
    }

    let turn = model.turn as usize;
    resolve_space_fauna_encounters(&mut model, turn, &mut StdRng::seed_from_u64(0x0FA5));

    assert!(model.missions.is_empty());
    let reports = model.players[0]
        .reports
        .iter()
        .filter(|report| report.is_space_fauna_encounter())
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 2);
    assert!(reports.iter().all(|report| {
        !report.surviving_attacker.has_army() && report.surviving_defender.has_army()
    }));
}

#[test]
fn protection_permission_is_planet_specific_and_controller_only() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;

    set_protection_permission_immediately(&mut model, 1, protected, 2, true).unwrap();

    assert!(model.map.get(protected).allows_protection(2));
    assert!(!model.map.get(protected).allows_protection(3));
    assert!(set_protection_permission_immediately(&mut model, 2, protected, 3, true).is_err());
    assert!(set_protection_permission_immediately(&mut model, 1, protected, 1, true).is_err());
    let loaded = PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap()).unwrap();
    assert!(loaded.state.map.get(protected).allows_protection(2));
}

#[test]
fn single_attack_revokes_only_the_attackers_protection_after_arrival() {
    let mut model = started_model(3);
    model.rules.space_fauna_percent = 0;
    let target = model.players[0].home_planet;
    let origin = model.players[1].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    set_protection_permission_immediately(&mut model, 1, target, 2, true).unwrap();
    set_protection_permission_immediately(&mut model, 1, target, 3, true).unwrap();
    model.map.get_mut(origin).army.insert(fighter, 1);
    model.map.get_mut(target).army.insert(Unit::war_sun(), 100);
    model.players[1].resources.deuterium = 1_000_000;

    let attack = TurnCommand::SendMission {
        mission_id: 299,
        origin,
        destination: target,
        objective: Icon::Attack,
        army: Army::from([(fighter, 1)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    let preview = preview_commands(&model, 2, std::slice::from_ref(&attack)).unwrap();

    assert!(preview.map.get(target).allows_protection(2));
    assert!(preview.map.get(target).allows_protection(3));
    assert_eq!(preview.missions.len(), 1);

    let turn = model.turn;
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, turn, Vec::new()),
            TurnSubmission::new(2, turn, vec![attack]),
            TurnSubmission::new(3, turn, Vec::new()),
        ],
    )
    .unwrap();
    assert!(model.map.get(target).allows_protection(2));
    for _ in 0..32 {
        if !model.missions.iter().any(|mission| mission.id == 299) {
            break;
        }
        assert!(model.map.get(target).allows_protection(2));
        empty_turn(&mut model);
    }

    assert!(!model.missions.iter().any(|mission| mission.id == 299));
    assert_eq!(model.map.get(target).controlled, Some(1));
    assert!(!model.map.get(target).allows_protection(2));
    assert!(model.map.get(target).allows_protection(3));
}

#[test]
fn protection_is_disabled_until_three_players_are_active() {
    let mut model = started_model(2);
    let protected = model.players[0].home_planet;

    assert!(set_protection_permission_immediately(&mut model, 1, protected, 2, true).is_err());
    assert!(model.map.get(protected).protection_permissions.is_empty());
    assert!(model.players[1].protection_intel.is_empty());
}

#[test]
fn protection_is_an_additional_hostile_world_objective_until_a_fleet_is_stationed() {
    let objectives = Icon::objectives(false, false, true, false);

    assert_eq!(
        objectives,
        vec![
            Icon::Colonize,
            Icon::Protect,
            Icon::Attack,
            Icon::Raid,
            Icon::Spy,
            Icon::Sabotage,
            Icon::MissileStrike,
            Icon::Destroy,
        ]
    );

    assert_eq!(Icon::objectives(false, false, true, true), vec![Icon::Protect]);
}

#[test]
fn revoked_protection_waits_for_orders_then_returns_unsent_fleets_next_turn() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let protector_home = model.players[1].home_planet;
    let cruiser = Unit::Ship(Ship::Cruiser);
    let fighter = Unit::Ship(Ship::LightFighter);

    assert!(set_protection_permission_immediately(&mut model, 1, protected, 2, true).unwrap());
    assert_eq!(model.players[1].protection_controller(model.map.get(protected)), Some(1));
    model.map.get_mut(protected).army.dock_protector(2, Army::from([(cruiser, 2)]));
    let mut travelling = Mission::new_with_id(
        900,
        model.turn as usize,
        2,
        model.map.get(protector_home),
        model.map.get(protected),
        Icon::Protect,
        Army::from([(fighter, 3)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    travelling.position =
        (model.map.get(protector_home).position + model.map.get(protected).position) * 0.5;
    model.missions.push(travelling);

    assert!(set_protection_permission_immediately(&mut model, 1, protected, 2, false).unwrap());

    model.players[1].resources.deuterium = 0;

    model.validate().unwrap();
    assert!(!model.map.get(protected).allows_protection(2));
    assert_eq!(model.map.get(protected).army.protector(2).unwrap().amount(&cruiser), 2);
    assert_eq!(model.players[1].protection_controller(model.map.get(protected)), Some(1));
    let in_flight = model.missions.iter().find(|mission| mission.id == 900).unwrap();
    assert_eq!((in_flight.destination, in_flight.objective), (protector_home, Icon::Deploy));
    assert_eq!(in_flight.return_objective, Some(Icon::Protect));
    assert_eq!(model.missions.len(), 1);
    let submissions = (1..=3)
        .map(|player| TurnSubmission::new(player, model.turn, Vec::new()))
        .collect::<Vec<_>>();
    let (next, _) = resolved_turn(&model, &submissions).unwrap();
    assert!(next.map.get(protected).army.protector(2).is_none());
    let stationed =
        next.missions.iter().find(|mission| mission.army.amount(&cruiser) == 2).unwrap();
    assert_eq!((stationed.origin, stationed.destination), (protected, protector_home));
    assert_eq!(stationed.return_objective, Some(Icon::Protect));
}

#[test]
fn revoked_protection_can_return_home_with_no_fuel_but_other_routes_still_cost_fuel() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let home = model.players[1].home_planet;
    let other = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    let army = Army::from([(fighter, 3)]);
    model.map.get_mut(protected).protection_permissions.insert(2);
    model.map.get_mut(protected).army.dock_protector(2, army.clone());
    set_protection_permission_immediately(&mut model, 1, protected, 2, false).unwrap();
    model.players[1].resources.deuterium = 0;

    let home_order = TurnCommand::SendMission {
        mission_id: 901,
        origin: protected,
        destination: home,
        objective: Icon::Deploy,
        army: army.clone(),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    let returned = preview_commands(&model, 2, std::slice::from_ref(&home_order)).unwrap();
    assert!(returned.missions[0].fuel_consumption(&returned.map) > 0);
    assert_eq!(returned.player(2).unwrap().resources.deuterium, 0);
    assert!(returned.map.get(protected).army.protector(2).is_none());
    assert_eq!(returned.missions[0].destination, home);

    let canceled = preview_commands(
        &returned,
        2,
        &[TurnCommand::RecallMission {
            mission_id: 901,
        }],
    );
    assert!(canceled.is_err());

    let other_order = TurnCommand::SendMission {
        mission_id: 902,
        origin: protected,
        destination: other,
        objective: Icon::Attack,
        army,
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    assert!(preview_commands(&model, 2, std::slice::from_ref(&other_order)).is_err());
    model.players[1].resources.deuterium = 1_000_000;
    let other_mission = preview_commands(&model, 2, &[other_order]).unwrap();
    assert_eq!(
        other_mission.player(2).unwrap().resources.deuterium,
        1_000_000 - other_mission.missions[0].fuel_consumption(&other_mission.map)
    );
}

#[test]
fn a_fleet_sent_from_revoked_protection_cannot_be_recalled_to_that_world() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let other = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    set_protection_permission_immediately(&mut model, 1, protected, 2, true).unwrap();
    model.map.get_mut(protected).army.dock_protector(2, Army::from([(fighter, 3)]));
    set_protection_permission_immediately(&mut model, 1, protected, 2, false).unwrap();
    model.players[1].resources.deuterium = 1_000_000;

    let send = TurnCommand::SendMission {
        mission_id: 903,
        origin: protected,
        destination: other,
        objective: Icon::Attack,
        army: Army::from([(fighter, 3)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    let launched = preview_commands(&model, 2, std::slice::from_ref(&send)).unwrap();
    let recall = TurnCommand::RecallMission {
        mission_id: 903,
    };
    assert!(preview_commands(&model, 2, &[send, recall.clone()]).is_err());
    assert!(preview_commands(&launched, 2, std::slice::from_ref(&recall)).is_err());

    let mut travelling = launched;
    travelling.missions[0].travel_turns = 1;
    assert!(preview_commands(&travelling, 2, &[recall]).is_err());
    assert!(travelling.map.get(protected).army.protector(2).is_none());
}

#[test]
fn revoked_protection_fleet_can_choose_a_different_destination() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let target = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    model.players[1].resources = Resources::new(1_000_000, 1_000_000, 1_000_000);
    model.map.get_mut(protected).army.dock_protector(2, Army::from([(fighter, 3)]));
    model.map.get_mut(protected).protection_permissions.insert(2);
    set_protection_permission_immediately(&mut model, 1, protected, 2, false).unwrap();
    let order = TurnCommand::SendMission {
        mission_id: 902,
        origin: protected,
        destination: target,
        objective: Icon::Attack,
        army: Army::from([(fighter, 3)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    let submissions = (1..=3)
        .map(|player| {
            TurnSubmission::new(
                player,
                model.turn,
                if player == 2 {
                    vec![order.clone()]
                } else {
                    Vec::new()
                },
            )
        })
        .collect::<Vec<_>>();
    let (next, _) = resolved_turn(&model, &submissions).unwrap();
    assert!(next.map.get(protected).army.protector(2).is_none());
    assert!(next.missions.iter().any(|mission| mission.id == 902 && mission.destination == target));
    assert!(!next
        .missions
        .iter()
        .any(|mission| mission.origin == protected
            && mission.return_objective == Some(Icon::Protect)));
}

#[test]
fn stationed_protection_can_launch_missions_or_recall_home_without_using_host_units() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let protector_home = model.players[1].home_planet;
    let target = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    model.players[1].resources = Resources::new(1_000_000, 1_000_000, 1_000_000);
    model.map.get_mut(protector_home).army.insert(fighter, 1);
    model.map.get_mut(protected).protection_permissions.insert(2);
    model.map.get_mut(protected).army.dock_protector(2, Army::from([(fighter, 5)]));
    let host_army = model.map.get(protected).army.controller().clone();
    let attack = TurnCommand::SendMission {
        mission_id: 700,
        origin: protected,
        destination: target,
        objective: Icon::Attack,
        army: Army::from([(fighter, 3)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };

    assert!(preview_commands(&model, 1, std::slice::from_ref(&attack)).is_err());
    let dispatched = preview_commands(&model, 2, &[attack]).unwrap();
    assert_eq!(dispatched.map.get(protected).army.controller(), &host_army);
    assert_eq!(dispatched.map.get(protected).army.protector(2).unwrap().amount(&fighter), 2);
    assert_eq!(dispatched.missions[0].army.amount(&fighter), 3);
    assert_eq!(dispatched.missions[0].destination, target);
    assert!(
        dispatched.player(2).unwrap().resources.deuterium < model.players[1].resources.deuterium
    );

    let preview = preview_commands(
        &model,
        2,
        &[TurnCommand::RecallProtection {
            mission_id: 701,
            planet_id: protected,
        }],
    )
    .unwrap();

    assert_eq!(preview.map.get(protected).army.controller(), &host_army);
    assert!(preview.map.get(protected).army.protector(2).is_none());
    assert_eq!(preview.missions.len(), 1);
    assert_eq!(
        (
            preview.missions[0].owner,
            preview.missions[0].origin,
            preview.missions[0].destination,
            preview.missions[0].objective,
            preview.missions[0].return_objective,
        ),
        (2, protected, protector_home, Icon::Deploy, Some(Icon::Protect))
    );
    assert_eq!(preview.missions[0].army.amount(&fighter), 5);

    let attack_protected_world = TurnCommand::SendMission {
        mission_id: 702,
        origin: protector_home,
        destination: protected,
        objective: Icon::Attack,
        army: Army::from([(fighter, 1)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: Default::default(),
        deep_cover: false,
        jump_gate: false,
    };
    assert!(preview_commands(&model, 2, &[attack_protected_world]).is_err());
}

#[test]
fn protection_departures_use_only_the_commanders_fleet_and_can_be_canceled() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let home = model.players[1].home_planet;
    let target = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    model.players[1].resources = Resources::new(1_000_000, 1_000_000, 1_000_000);
    model.map.get_mut(protected).army.insert(fighter, 17);
    model.map.get_mut(protected).protection_permissions.extend([2, 3]);
    model.map.get_mut(protected).dock_protecting_fleet(2, Army::from([(fighter, 5)]));
    model.map.get_mut(protected).dock_protecting_fleet(3, Army::from([(fighter, 11)]));
    model.map.get_mut(target).protection_permissions.insert(2);
    let initial = model.map.get(protected).clone();

    for (objective, destination) in
        [(Icon::Attack, target), (Icon::Deploy, home), (Icon::Protect, target)]
    {
        for count in [3, 5, 6] {
            let command = TurnCommand::SendMission {
                mission_id: 703,
                origin: protected,
                destination,
                objective,
                army: Army::from([(fighter, count)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
                deep_cover: false,
                jump_gate: false,
            };
            let result = preview_commands(&model, 2, std::slice::from_ref(&command));
            if count > 5 {
                assert!(result.is_err(), "host and other protector units must stay unavailable");
                continue;
            }
            let dispatched = result.unwrap();
            let origin = dispatched.map.get(protected);
            assert_eq!(origin.army.controller(), initial.army.controller());
            assert_eq!(origin.army.protector(3), initial.army.protector(3));
            assert_eq!(origin.army.protector(2).map_or(0, |army| army.amount(&fighter)), 5 - count);
            assert_eq!(origin.can_launch_mission(2), count < 5);
            assert_eq!(origin.controlled, initial.controlled);
            assert_eq!(origin.protection_permissions, initial.protection_permissions);
            assert!(!dispatched.missions[0].is_returning());
            let mut loaded =
                PersistedGame::from_json(PersistedGame::new(dispatched).to_json().unwrap())
                    .unwrap();
            assert!(!loaded.state.missions[0].is_returning());
            if matches!(objective, Icon::Deploy | Icon::Protect) {
                loaded.state.missions[0].position = loaded.state.map.get(destination).position;
                empty_turn(&mut loaded.state);
                let report = loaded.state.player(2).unwrap().reports.last().unwrap();
                assert_eq!(report.mission.objective, objective);
                assert!(!report.hidden, "a new deployment must produce a visible arrival report");
                assert_eq!(
                    loaded
                        .state
                        .map
                        .get(destination)
                        .mission_origin_army(2)
                        .unwrap()
                        .amount(&fighter),
                    model
                        .map
                        .get(destination)
                        .mission_origin_army(2)
                        .map_or(0, |army| army.amount(&fighter))
                        + count,
                );
            }

            let canceled = preview_commands(
                &model,
                2,
                &[
                    command,
                    TurnCommand::RecallMission {
                        mission_id: 703,
                    },
                ],
            )
            .unwrap();
            assert!(canceled.missions.is_empty());
            assert_eq!(canceled.map.get(protected).army, initial.army);
            assert_eq!(canceled.player(2).unwrap().resources, model.players[1].resources);
        }
    }

    model.map.get_mut(protected).army.remove_protector(2);
    assert!(
        !model.map.get(protected).can_launch_mission(2),
        "permission alone is not a dispatch pool"
    );
}

#[test]
fn joint_missions_can_dispatch_controller_and_protector_units_from_the_same_world() {
    let mut model = started_model(3);
    let origin = model.players[0].home_planet;
    let target = model.players[2].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    model.map.get_mut(origin).army.insert(fighter, 7);
    model.map.get_mut(origin).protection_permissions.insert(2);
    model.map.get_mut(origin).dock_protecting_fleet(2, Army::from([(fighter, 5)]));
    for player in &mut model.players {
        player.resources.deuterium = 1_000_000;
    }
    for leader in [1, 2] {
        for protector_count in [5, 6] {
            let mut contributions = vec![
                JointAttackContribution {
                    player_id: 1,
                    origin,
                    army: Army::from([(fighter, 3)]),
                    bombing: BombingRaid::None,
                    combat_probes: false,
                    battle_plan: Default::default(),
                },
                JointAttackContribution {
                    player_id: 2,
                    origin,
                    army: Army::from([(fighter, protector_count)]),
                    bombing: BombingRaid::None,
                    combat_probes: false,
                    battle_plan: Default::default(),
                },
            ];
            if leader == 2 {
                contributions.reverse();
            }
            let result = preview_commands(
                &model,
                leader,
                &[TurnCommand::SendJointMission {
                    attack_id: 704,
                    mission_id: 705,
                    destination: target,
                    objective: Icon::Attack,
                    bombing: BombingRaid::None,
                    combat_probes: false,
                    contributions,
                }],
            );
            if protector_count > 5 {
                assert!(result.is_err());
                continue;
            }
            let dispatched = result.unwrap();
            assert_eq!(dispatched.missions.len(), 2);
            assert_eq!(dispatched.map.get(origin).army.amount(&fighter), 4);
            assert!(dispatched.map.get(origin).army.protector(2).is_none());
            assert_eq!(dispatched.map.get(origin).controlled, Some(1));
            assert!(!dispatched.map.get(origin).can_launch_mission(2));
            PersistedGame::new(dispatched).validate().unwrap();
        }
    }
}

#[test]
fn joint_missions_require_at_least_three_active_players() {
    let model = started_model(2);
    let command = TurnCommand::SendJointMission {
        attack_id: 706,
        mission_id: 707,
        destination: model.players[1].home_planet,
        objective: Icon::Attack,
        bombing: BombingRaid::None,
        combat_probes: false,
        contributions: Vec::new(),
    };

    assert!(matches!(
        preview_commands(&model, 1, &[command]),
        Err(GameError::InvalidCommand { reason, .. })
            if reason == "joint attacks require at least three active players"
    ));
}

#[test]
fn same_turn_protection_arrives_before_an_attack() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    let protector_home = model.players[1].home_planet;
    let attacker_home = model.players[2].home_planet;
    let support = Army::from([(Unit::Ship(Ship::Cruiser), 3)]);
    model.map.get_mut(protected).protection_permissions.insert(2);
    let mut protection = Mission::new_with_id(
        702,
        model.turn as usize,
        2,
        model.map.get(protector_home),
        model.map.get(protected),
        Icon::Protect,
        support.clone(),
        BombingRaid::None,
        false,
        false,
        None,
    );
    protection.position = model.map.get(protected).position;
    let mut attack = Mission::new_with_id(
        703,
        model.turn as usize,
        3,
        model.map.get(attacker_home),
        model.map.get(protected),
        Icon::Attack,
        Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    attack.position = model.map.get(protected).position;
    model.missions.extend([protection, attack]);

    empty_turn(&mut model);

    let report = model.players[2].reports.iter().find(|report| report.mission.id == 703).unwrap();
    assert_eq!(report.planet.army.protector(2), Some(&support));
    assert_eq!(report.defender_players(), vec![1, 2]);
    let defenders = &report.combat_report.as_ref().unwrap().rounds[0].defender;
    assert!(defenders.iter().any(|unit| unit.owner == Some(1)));
    assert!(defenders.iter().any(|unit| unit.owner == Some(2)));
    assert_eq!(model.map.get(protected).army, report.surviving_defender);
    assert!(report.surviving_defender.protector(2).is_some());
}

#[test]
fn planet_persists_one_owner_aware_garrison_instead_of_parallel_armies() {
    let mut model = started_model(3);
    let protected = model.players[0].home_planet;
    model
        .map
        .get_mut(protected)
        .army
        .dock_protector(2, Army::from([(Unit::Ship(Ship::Cruiser), 2)]));

    let json = serde_json::to_value(model.map.get(protected)).unwrap();
    assert!(json.get("protecting_fleets").is_none());
    assert!(json["army"].get("controller").is_some());
    assert!(json["army"]["protectors"].get("2").is_some());

    let restored: Planet = serde_json::from_value(json).unwrap();
    assert_eq!(restored.army, model.map.get(protected).army);
}

#[test]
fn every_home_planet_starts_with_five_rocket_launchers() {
    for player_count in 1..=4 {
        let mut model = GameModel::new(
            [player_count; 32],
            GameRules {
                player_count,
                practice_mode: player_count == 1,
                ..GameRules::default()
            },
        )
        .unwrap();
        model.start().unwrap();
        for player in &model.players {
            assert_eq!(model.map.solar_band(player.home_planet), Some(SolarBand::Temperate));
            assert_eq!(
                model
                    .map
                    .get(player.home_planet)
                    .army
                    .amount(&Unit::Defense(Defense::RocketLauncher)),
                5
            );
        }
    }
}

#[test]
/// Proves identical state and submissions produce byte-identical next state.
fn resolution_is_deterministic() {
    let mut left = started_model(2);
    let mut right = left.clone();
    let submissions = left
        .players
        .iter()
        .map(|player| TurnSubmission::new(player.id, left.turn, Vec::new()))
        .collect::<Vec<_>>();

    assert_eq!(resolve_turn(&mut left, &submissions), resolve_turn(&mut right, &submissions));
    assert_eq!(
        serde_json::to_vec(&PersistedGame::new(left)).unwrap(),
        serde_json::to_vec(&PersistedGame::new(right)).unwrap()
    );
}

#[test]
/// Validates every supported multiplayer player count.
fn supports_two_through_four_players() {
    for count in 2..=4 {
        let model = started_model(count);
        assert_eq!(model.players.len(), usize::from(count));
        assert_eq!(
            model.players.iter().map(|player| player.id).collect::<HashSet<_>>().len(),
            usize::from(count)
        );
    }
}

#[test]
/// Advances a one-player practice match without declaring an automatic victory.
fn local_practice_resolves_immediately_and_stays_active() {
    let mut model = GameModel::new(
        [1; 32],
        GameRules {
            player_count: 1,
            practice_mode: true,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let result = resolve_turn(&mut model, &[TurnSubmission::new(1, 1, Vec::new())]).unwrap();
    assert_eq!(result.turn, 2);
    assert!(!result.finished);
    assert_eq!(model.status, MatchStatus::Active);
    assert!(!model.players[0].spectator);
}

#[test]
/// Multi-player practice uses the normal elimination victory condition.
fn two_player_local_practice_finishes_when_one_empire_survives() {
    let mut model = GameModel::new(
        [2; 32],
        GameRules {
            player_count: 2,
            practice_mode: true,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let defeated_home = model.players[1].home_planet;
    let planet = model.map.get_mut(defeated_home);
    planet.owned = Some(1);
    planet.controlled = Some(1);
    model.players[1].spectator = true;

    let result = resolve_turn(&mut model, &[TurnSubmission::new(1, 1, Vec::new())]).unwrap();

    assert!(result.finished);
    assert_eq!(result.winner, Some(1));
    assert_eq!(model.status, MatchStatus::Finished);
}

#[test]
fn testing_boost_affects_owned_planets_and_all_buildings_on_controlled_moons() {
    let mut model = GameModel::new(
        [1; 32],
        GameRules {
            player_count: 1,
            practice_mode: true,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let home = model.players[0].home_planet;
    let moon = model.map.moons()[0].id;
    model.map.get_mut(moon).controlled = Some(1);
    model.map.get_mut(moon).army.insert(Unit::Ship(Ship::Cruiser), 2);
    let mut available = model
        .map
        .planets()
        .into_iter()
        .filter(|planet| !planet.is_moon() && planet.id != home)
        .map(|planet| planet.id);
    let colony = available.next().unwrap();
    let controlled_only = available.next().unwrap();
    model.map.get_mut(colony).owned = Some(1);
    model.map.get_mut(colony).controlled = Some(1);
    model.map.get_mut(controlled_only).controlled = Some(1);
    let original_moon_cruisers = model.map.get(moon).army.amount(&Unit::Ship(Ship::Cruiser));
    let original_controlled_army = model.map.get(controlled_only).army.clone();
    let commands = vec![
        TurnCommand::PracticeBoost,
        TurnCommand::BuyUnits {
            planet_id: home,
            unit: Unit::war_sun(),
            count: 1,
        },
    ];
    let preview = preview_commands(&model, 1, &commands).unwrap();

    for building in Unit::lunar_buildings() {
        assert_eq!(
            preview.map.get(moon).army.amount(&building),
            Building::MAX_LEVEL,
            "unexpected testing amount for {building:?} on controlled moon {moon}"
        );
    }
    assert_eq!(
        preview.map.get(moon).army.amount(&Unit::Ship(Ship::Cruiser)),
        original_moon_cruisers
    );
    assert!(preview.map.get(moon).fields_consumed() > preview.map.get(moon).max_fields());
    assert_eq!(preview.map.get(controlled_only).army, original_controlled_army);
    for (planet_id, is_home) in [(home, true), (colony, false)] {
        for unit in Unit::all().into_iter().flatten() {
            let expected = if unit.valid_on(false) {
                match unit {
                    Unit::Building(Building::ColonialAdministration) if is_home => 0,
                    Unit::Building(Building::Senate) if !is_home => 0,
                    Unit::Building(Building::Senate) | Unit::Defense(Defense::SpaceDock) => 1,
                    Unit::Building(_) => Building::MAX_LEVEL,
                    Unit::Ship(_) | Unit::Defense(_) => {
                        model.map.get(planet_id).army.amount(&unit) + 3
                    },
                    Unit::Fauna(_) => 0,
                }
            } else {
                0
            };
            assert_eq!(
                preview.map.get(planet_id).army.amount(&unit),
                expected,
                "unexpected testing amount for {unit:?} on owned planet {planet_id}"
            );
        }
    }

    let mut preview_rng_state = preview.rng.clone();
    let mut preview_rng = preview_rng_state.next_rng();
    let expected_resources = preview.players[0].resources
        + preview.players[0]
            .energy_grid(&preview.map)
            .scale_resources(preview.players[0].raw_resource_production(&preview.map))
        + recycler_production(
            &preview.map,
            &preview.players,
            1,
            preview.turn as usize,
            &mut preview_rng,
        );
    resolve_turn(&mut model, &[TurnSubmission::new(1, 1, commands)]).unwrap();
    assert_eq!(model.turn, 2);
    assert_eq!(model.status, MatchStatus::Active);
    assert_eq!(model.players[0].resources, expected_resources);
    assert_eq!(model.map.get(home).army.amount(&Unit::war_sun()), 4);
    assert_eq!(model.map.get(colony).army.amount(&Unit::war_sun()), 3);
    for building in Unit::lunar_buildings() {
        assert_eq!(model.map.get(moon).army.amount(&building), Building::MAX_LEVEL);
    }
    assert_eq!(model.map.get(moon).army.amount(&Unit::Ship(Ship::Cruiser)), original_moon_cruisers);
    assert_eq!(model.map.get(controlled_only).army, original_controlled_army);
}

#[test]
fn testing_boost_projects_in_standard_games() {
    let model = started_model(2);
    let resources = model.players[0].resources;
    let home = model.players[0].home_planet;
    let preview = preview_commands(&model, 1, &[TurnCommand::PracticeBoost]).unwrap();
    assert_eq!(preview.players[0].resources, resources + 1_000usize);
    assert_eq!(preview.map.get(home).army.amount(&Unit::war_sun()), 3);
}

#[test]
fn standard_multiplayer_replays_testing_boost_for_every_peer() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let home = model.players[0].home_planet;
    let resources = model.players[0].resources;
    let commands = vec![TurnCommand::PracticeBoost];
    let preview = preview_commands(&model, player_id, &commands).unwrap();
    assert_eq!(preview.players[0].resources, resources + 1_000usize);
    assert_eq!(preview.map.get(home).army.amount(&Unit::war_sun()), 3);

    resolve_turn(
        &mut model,
        &[TurnSubmission::new(player_id, 1, commands), TurnSubmission::new(2, 1, Vec::new())],
    )
    .unwrap();
    assert_eq!(model.turn, 2);
    assert_eq!(model.map.get(home).army.amount(&Unit::war_sun()), 3);
}

#[test]
fn abandoning_a_planet_keeps_control_only_while_a_fleet_remains() {
    let model = started_model(2);
    let player_id = model.players[0].id;
    let planet_id = model
        .map
        .planets()
        .into_iter()
        .find(|planet| model.players.iter().all(|player| player.home_planet != planet.id))
        .unwrap()
        .id;
    let fighter = Unit::Ship(Ship::LightFighter);

    for stationed_fighters in [0, 1] {
        let mut state = model.clone();
        let planet = state.map.get_mut(planet_id);
        planet.army.clear();
        planet.colonize(player_id);
        // Owned planets are controlled by definition. Exercise the sparse presentation form that
        // triggered the same-turn Voronoi fade, where that redundant value is not populated.
        planet.controlled = None;
        planet.army.insert(fighter, stationed_fighters);

        let preview = preview_commands(
            &state,
            player_id,
            &[TurnCommand::AbandonPlanet {
                planet_id,
            }],
        )
        .unwrap();
        let abandoned = preview.map.get(planet_id);

        assert_eq!(abandoned.owned, None);
        assert_eq!(
            abandoned.controlled,
            (stationed_fighters > 0).then_some(player_id),
            "control must follow stationed units immediately in the turn preview"
        );
    }
}

#[test]
fn direct_colonization_adds_balanced_starter_infrastructure() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let planet_id =
        model.map.planets().into_iter().find(|planet| planet.controlled.is_none()).unwrap().id;
    let planet = model.map.get_mut(planet_id);
    planet.controlled = Some(player_id);
    planet.army.clear();
    planet.army.insert(Unit::colony_ship(), 1);

    apply_colonize(&mut model, player_id, planet_id).unwrap();

    let planet = model.map.get(planet_id);
    for building in [
        Building::MetalMine,
        Building::CrystalMine,
        Building::DeuteriumSynthesizer,
        Building::Reactor,
    ] {
        assert_eq!(planet.army.amount(&Unit::Building(building)), 1, "{building:?}");
    }
    assert_eq!(planet.army.amount(&Unit::colony_ship()), 0);
    assert_eq!(EnergyGrid::for_world(&model.map, planet).balance(), 0);
}

#[test]
fn recycler_salvage_bypasses_empire_grid_brownouts() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let asteroid_targets = recycler_asteroid_targets(&model.map);
    let home = model.players[0].home_planet;
    let reachable_world = *asteroid_targets
        .keys()
        .next()
        .expect("generated map should have a world in Recycler range");
    let reachable_position = model.map.get(reachable_world).position;
    let planet = model.map.get_mut(home);
    planet.position = reachable_position;
    planet.army.insert(Unit::Building(Building::Recycler), Building::MAX_LEVEL);
    assert!(recycler_asteroid_targets(&model.map).contains_key(&home));

    model
        .map
        .get_mut(home)
        .army
        .insert(Unit::Building(Building::OrbitalRailgun), Building::MAX_LEVEL);
    model.players[0].resources = Resources::default();
    let grid = model.players[0].energy_grid(&model.map);
    assert_eq!(grid.efficiency_percent(), 30, "test requires the maximum brownout penalty");

    let powered_production =
        grid.scale_resources(model.players[0].raw_resource_production(&model.map));
    let mut expected_rng_state = model.rng.clone();
    let mut expected_rng = expected_rng_state.next_rng();
    let salvage = recycler_production(
        &model.map,
        &model.players,
        player_id,
        model.turn as usize,
        &mut expected_rng,
    );
    assert!(!salvage.is_empty());
    assert_ne!(salvage, grid.scale_resources(salvage));

    advance_simulation(&mut model).unwrap();

    assert_eq!(model.players[0].resources, powered_production + salvage);
}

#[test]
/// Persists practice mode explicitly and accepts every locally controlled player count.
fn practice_rules_are_explicit() {
    let mut json = serde_json::to_value(GameRules::default()).unwrap();
    assert_eq!(json.get("practice_mode"), Some(&serde_json::json!(false)));
    assert_eq!(json.get("independent_populations"), Some(&serde_json::json!(false)));
    let loaded: GameRules = serde_json::from_value(json.clone()).unwrap();
    assert!(!loaded.practice_mode);
    json.as_object_mut().unwrap().remove("independent_populations");
    let legacy: GameRules = serde_json::from_value(json).unwrap();
    assert!(!legacy.independent_populations);
    for player_count in 1..=4 {
        assert!(GameModel::new(
            [player_count; 32],
            GameRules {
                player_count,
                practice_mode: true,
                ..GameRules::default()
            }
        )
        .is_ok());
    }
    for player_count in [0, 5, u8::MAX] {
        assert!(matches!(
            GameModel::new(
                [player_count; 32],
                GameRules {
                    player_count,
                    practice_mode: true,
                    ..GameRules::default()
                }
            ),
            Err(GameError::InvalidPlayerCount(value)) if value == player_count
        ));
    }
}

#[test]
/// Rejects player counts outside the public contract.
fn rejects_player_count_boundaries() {
    for count in [0, 1, 5, u8::MAX] {
        let result = GameModel::new(
            [count; 32],
            GameRules {
                player_count: count,
                ..GameRules::default()
            },
        );
        assert!(matches!(result, Err(GameError::InvalidPlayerCount(value)) if value == count));
    }
}

#[test]
/// Rejects missing, duplicate, and stale simultaneous submissions.
fn validates_submission_set() {
    let model = started_model(2);
    let first = TurnSubmission::new(1, model.turn, Vec::new());
    assert!(matches!(
        resolve_turn(&mut model.clone(), std::slice::from_ref(&first)),
        Err(GameError::MissingSubmission(2))
    ));
    assert!(matches!(
        resolve_turn(&mut model.clone(), &[first.clone(), first]),
        Err(GameError::DuplicateSubmission(1))
    ));
    let stale = model
        .players
        .iter()
        .map(|player| TurnSubmission::new(player.id, 0, Vec::new()))
        .collect::<Vec<_>>();
    assert!(matches!(resolve_turn(&mut model.clone(), &stale), Err(GameError::StaleTurn { .. })));

    let oversized = TurnSubmission::new(
        1,
        model.turn,
        vec![
            TurnCommand::AbandonPlanet {
                planet_id: 0
            };
            MAX_COMMANDS_PER_SUBMISSION + 1
        ],
    );
    let second = TurnSubmission::new(2, model.turn, Vec::new());
    assert!(matches!(
        resolve_turn(&mut model.clone(), &[oversized, second]),
        Err(GameError::InvalidCommand {
            player_id: 1,
            ..
        })
    ));
}

#[test]
/// Mission commands produced by the UI may include unselected zero-count ship entries.
fn mission_commands_ignore_zero_count_units() {
    let mut model = started_model(2);
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let heavy_fighter = Unit::Ship(Ship::HeavyFighter);
    model.map.get_mut(origin).army.insert(heavy_fighter, 2);
    let selected = Army::from([(heavy_fighter, 2), (Unit::Ship(Ship::LightFighter), 0)]);

    apply_mission(
        &mut model,
        1,
        7,
        origin,
        destination,
        Icon::Attack,
        &selected,
        BombingRaid::None,
        false,
        BattlePlan::default(),
        false,
        false,
        None,
    )
    .unwrap();

    assert_eq!(model.missions[0].army, Army::from([(heavy_fighter, 2)]));
    assert_eq!(model.map.get(origin).army.amount(&heavy_fighter), 0);
}

#[test]
fn recalling_a_mission_launched_in_the_same_turn_restores_the_exact_prelaunch_state() {
    let mut model = started_model(3);
    let player_id = model.players[0].id;
    let destination = model.players[2].home_planet;
    let origin = model
        .map
        .planets()
        .into_iter()
        .find(|planet| !planet.is_moon() && planet.controlled.is_none())
        .unwrap()
        .id;
    let fighter = Unit::Ship(Ship::LightFighter);
    let origin_planet = model.map.get_mut(origin);
    origin_planet.controlled = Some(player_id);
    origin_planet.army = Army::from([(fighter, 3)]).into();
    origin_planet.protection_permissions.insert(2);
    model.players[0].resources = Resources::new(100_000, 100_000, 100_000);
    let before = serde_json::to_value(&model).unwrap();
    let mission_id = 8_001;
    let commands = [
        TurnCommand::SendMission {
            mission_id,
            origin,
            destination,
            objective: Icon::Attack,
            army: Army::from([(fighter, 3)]),
            bombing: BombingRaid::None,
            combat_probes: false,
            battle_plan: Default::default(),
            deep_cover: false,
            jump_gate: false,
        },
        TurnCommand::RecallMission {
            mission_id,
        },
    ];

    let preview = preview_commands(&model, player_id, &commands).unwrap();

    assert_eq!(serde_json::to_value(preview).unwrap(), before);
}

#[test]
fn every_recallable_mission_type_can_be_recalled_from_its_current_position_for_free() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 0;
    let player_id = model.players[0].id;
    let original_origin = model.players[0].home_planet;
    let outbound_destination = model.players[1].home_planet;
    let current_position = model
        .map
        .get(original_origin)
        .position
        .lerp(model.map.get(outbound_destination).position, 0.6);

    for (index, (objective, army)) in [
        (Icon::Deploy, Army::from([(Unit::Ship(Ship::LightFighter), 1)])),
        (Icon::Colonize, Army::from([(Unit::colony_ship(), 1)])),
        (Icon::Attack, Army::from([(Unit::Ship(Ship::Bomber), 1)])),
        (Icon::Spy, Army::from([(Unit::probe(), MIN_SPY_PROBES)])),
        (Icon::Destroy, Army::from([(Unit::war_sun(), 1)])),
    ]
    .into_iter()
    .enumerate()
    {
        let mut state = model.clone();
        let mut mission = Mission::new_with_id(
            100 + index as u64,
            state.turn as usize,
            player_id,
            state.map.get(original_origin),
            state.map.get(outbound_destination),
            objective,
            army,
            if objective == Icon::Attack {
                BombingRaid::Economic
            } else {
                BombingRaid::None
            },
            objective == Icon::Spy,
            false,
            None,
        );
        mission.position = current_position;
        mission.travel_turns = 1;
        state.missions.push(mission);
        let resources = state.player(player_id).unwrap().resources;

        let mut preview = preview_commands(
            &state,
            player_id,
            &[TurnCommand::RecallMission {
                mission_id: 100 + index as u64,
            }],
        )
        .unwrap();
        preview.validate().unwrap();
        let recalled = &preview.missions[0];

        assert_eq!(preview.player(player_id).unwrap().resources, resources);
        assert_eq!(recalled.position, current_position);
        assert_eq!(recalled.origin, outbound_destination);
        assert_eq!(recalled.destination, original_origin);
        assert_eq!(recalled.travel_turns, 0);
        assert_eq!(recalled.objective, Icon::Deploy);
        assert_eq!(recalled.return_objective, Some(objective));
        assert_eq!(recalled.bombing, BombingRaid::None);
        assert!(!recalled.combat_probes);
        assert!(!recalled.jump_gate);
        assert!(recalled.is_returning());
        assert!(recalled.logs.contains("Mission recalled to planet"));
        assert!(preview.players[0].reports.is_empty());
        let returning_army = preview.missions[0].army.clone();
        for _ in 0..100 {
            if preview.missions.is_empty() {
                break;
            }
            assert!(preview.players[0].reports.is_empty(), "{objective:?}: not docked yet");
            empty_turn(&mut preview);
        }
        assert!(preview.missions.is_empty(), "{objective:?}: fleet never returned");
        assert_eq!(preview.players[0].reports.len(), 1);
        let report = &preview.players[0].reports[0];
        assert!(!report.hidden);
        assert_eq!(report.mission.return_objective, Some(objective));
        assert_eq!(report.mission.destination, original_origin);
        assert_eq!(report.surviving_attacker, returning_army);
        assert!(report.combat_report.is_none());
        let restored =
            PersistedGame::from_json(PersistedGame::new(preview.clone()).to_json().unwrap())
                .unwrap();
        assert_eq!(restored.state.players[0].reports[0].mission.return_objective, Some(objective));
        assert!(!restored.state.players[0].reports[0].hidden);
        empty_turn(&mut preview);
        assert_eq!(preview.players[0].reports.len(), 1, "{objective:?}: only report docking once");
    }
}

#[test]
fn simultaneous_returns_keep_each_missions_report_and_original_objective() {
    for allied_port in [false, true] {
        let mut model = started_model(3);
        model.rules.space_fauna_percent = 0;
        let home = model.players[0].home_planet;
        let port = if allied_port {
            model.players[1].home_planet
        } else {
            home
        };
        let origin = model.players[2].home_planet;
        if allied_port {
            set_protection_permission_immediately(&mut model, 2, port, 1, true).unwrap();
        }
        let fighter = Unit::Ship(Ship::LightFighter);
        let before = model.map.get(port).army.combined_amount(&fighter);
        for (index, objective) in
            [Some(Icon::Attack), Some(Icon::Spy), Some(Icon::Attack), None].into_iter().enumerate()
        {
            let mut mission = Mission::new_with_id(
                100 + index as u64,
                model.turn as usize,
                1,
                model.map.get(origin),
                model.map.get(port),
                Icon::Deploy,
                Army::from([(fighter, 1)]),
                BombingRaid::None,
                false,
                false,
                None,
            );
            mission.return_objective = objective;
            mission.position = model.map.get(port).position;
            model.missions.push(mission);
        }
        empty_turn(&mut model);
        assert!(model.missions.is_empty());
        assert_eq!(model.map.get(port).army.combined_amount(&fighter), before + 4);
        let reports = &model.players[0].reports;
        assert_eq!(reports.len(), 4, "allied port {allied_port}");
        for (index, objective) in
            [Some(Icon::Attack), Some(Icon::Spy), Some(Icon::Attack), None].into_iter().enumerate()
        {
            let report =
                reports.iter().find(|report| report.mission.id == 100 + index as u64).unwrap();
            assert!(!report.hidden);
            assert_eq!(report.mission.return_objective, objective);
            assert_eq!(report.surviving_attacker.amount(&fighter), 1);
            assert!(report.combat_report.is_none());
        }
        empty_turn(&mut model);
        assert_eq!(model.players[0].reports.len(), 4);
    }
}

#[test]
fn missile_strikes_cannot_be_recalled_once_launched() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    model.missions.push(Mission::new_with_id(
        70,
        model.turn as usize,
        player_id,
        model.map.get(origin),
        model.map.get(destination),
        Icon::MissileStrike,
        Army::from([(Unit::interplanetary_missile(), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    ));

    assert!(matches!(
        preview_commands(
            &model,
            player_id,
            &[TurnCommand::RecallMission { mission_id: 70 }]
        ),
        Err(GameError::InvalidCommand { reason, .. })
            if reason == "missile strikes cannot be recalled once launched"
    ));
}

#[test]
fn allied_attacks_cannot_be_recalled_once_launched() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    let mut mission = Mission::new_with_id(
        72,
        model.turn as usize,
        player_id,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        Army::from([(fighter, 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.joint_attack = Some(JointAttackMission {
        id: 44,
        leader: player_id,
        arrival_turn: model.turn as usize + 1,
        attackers: std::collections::BTreeMap::from([(player_id, mission.army.clone())]),
        origins: std::collections::BTreeMap::from([(player_id, origin)]),
        ..Default::default()
    });
    model.missions.push(mission);

    assert!(matches!(
        preview_commands(
            &model,
            player_id,
            &[TurnCommand::RecallMission { mission_id: 72 }]
        ),
        Err(GameError::InvalidCommand { reason, .. })
            if reason == "allied attacks cannot be recalled once launched"
    ));
}

#[test]
fn recall_commands_reject_foreign_missing_and_already_returning_missions() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    model.missions.push(Mission::new_with_id(
        71,
        model.turn as usize,
        player_id,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        Army::from([(Unit::probe(), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    ));

    assert!(matches!(
        preview_commands(
            &model,
            model.players[1].id,
            &[TurnCommand::RecallMission {
                mission_id: 71
            }]
        ),
        Err(GameError::InvalidCommand { .. })
    ));
    assert!(matches!(
        preview_commands(
            &model,
            player_id,
            &[TurnCommand::RecallMission {
                mission_id: u64::MAX
            }]
        ),
        Err(GameError::InvalidCommand { .. })
    ));

    let recalled = preview_commands(
        &model,
        player_id,
        &[TurnCommand::RecallMission {
            mission_id: 71,
        }],
    )
    .unwrap();
    assert!(matches!(
        preview_commands(
            &recalled,
            player_id,
            &[TurnCommand::RecallMission {
                mission_id: 71
            }]
        ),
        Err(GameError::InvalidCommand { .. })
    ));
}

#[test]
fn departing_planets_and_moons_release_control_only_when_vacant() {
    let base = started_model(2);
    let player_id = base.players[0].id;
    let destination = base.players[0].home_planet;
    let planet = base
        .map
        .planets()
        .into_iter()
        .find(|planet| base.players.iter().all(|player| player.home_planet != planet.id))
        .unwrap()
        .id;
    let moon = base.map.moons()[0].id;
    let fighter = Unit::Ship(Ship::LightFighter);

    for (world_id, building) in
        [(planet, Unit::Building(Building::MetalMine)), (moon, Unit::Building(Building::LunarBase))]
    {
        for (building_count, stationed_fighters, expected_control) in
            [(0, 1, None), (1, 1, Some(player_id)), (0, 2, Some(player_id))]
        {
            let mut model = base.clone();
            let world = model.map.get_mut(world_id);
            world.owned = None;
            world.controlled = Some(player_id);
            world.army.clear();
            world.army.insert(building, building_count);
            world.army.insert(fighter, stationed_fighters);

            apply_mission(
                &mut model,
                player_id,
                100 + world_id as u64,
                world_id,
                destination,
                Icon::Deploy,
                &Army::from([(fighter, 1)]),
                BombingRaid::None,
                false,
                BattlePlan::default(),
                false,
                false,
                None,
            )
            .unwrap();

            assert_eq!(
                model.map.get(world_id).controlled,
                expected_control,
                "control must match the buildings and ships left on world {world_id}"
            );
        }
    }
}

#[test]
fn escorted_colonization_mission_claims_a_conquered_planet() {
    let mut model = started_model(2);
    let owner = model.players[0].id;
    let origin = model.players[0].home_planet;
    let destination =
        model.map.planets().into_iter().find(|planet| planet.controlled.is_none()).unwrap().id;
    let position = model.map.get(destination).position;
    let fighter = Unit::Ship(Ship::LightFighter);
    let colony_ship = Unit::colony_ship();
    model.players[0].resources.deuterium = 100_000;
    model.map.get_mut(origin).army.insert(fighter, 5);
    model.map.get_mut(origin).army.insert(colony_ship, 2);

    for (id, objective, army) in [
        (71, Icon::Attack, Army::from([(fighter, 3)])),
        (72, Icon::Colonize, Army::from([(fighter, 2), (colony_ship, 2)])),
    ] {
        apply_mission(
            &mut model,
            owner,
            id,
            origin,
            destination,
            objective,
            &army,
            BombingRaid::None,
            false,
            BattlePlan::default(),
            false,
            false,
            None,
        )
        .unwrap();
        model.missions[0].position = position;
        empty_turn(&mut model);

        let target = model.map.get(destination);
        let report = model.players[0].reports.last().unwrap();
        assert_eq!(target.controlled, Some(owner));
        assert_eq!(report.winner(), Some(owner));
        assert!(!report.is_stalemate());
        assert!(model.missions.is_empty());
        if objective == Icon::Attack {
            assert_eq!(target.owned, None);
            assert_eq!(target.army.amount(&fighter), 3);
            assert!(!report.planet_colonized);
        } else {
            assert_eq!(target.owned, Some(owner));
            assert_eq!(target.army.amount(&fighter), 5);
            assert_eq!(target.army.amount(&colony_ship), 1);
            assert!(report.planet_colonized);
            assert_eq!(report.destination_owned, Some(owner));
            assert!(target.has_buildings());
        }
    }
}

#[test]
fn colonize_missions_preserve_intent_through_friendly_ownership_changes() {
    for (owned_midway, owned_on_arrival) in [(false, false), (true, false), (true, true)] {
        let mut model = started_model(2);
        let player = model.players[0].clone();
        let origin = model.map.get(player.home_planet).clone();
        let destination = model
            .map
            .planets()
            .into_iter()
            .find(|planet| planet.controlled.is_none())
            .unwrap()
            .clone();
        let mut mission = Mission::new_with_id(
            71,
            model.turn as usize,
            player.id,
            &origin,
            &destination,
            Icon::Colonize,
            Army::from([(Unit::colony_ship(), 1)]),
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position =
            destination.position + bevy::math::Vec2::X * Planet::SIZE * mission.speed() * 5.0;
        model.missions.push(mission);
        let fighter = Unit::Ship(Ship::LightFighter);
        let target = model.map.get_mut(destination.id);
        target.controlled = Some(player.id);
        target.owned = owned_midway.then_some(player.id);
        target.army = Army::from([(fighter, 3)]).into();

        let submissions = model
            .players
            .iter()
            .map(|candidate| TurnSubmission::new(candidate.id, model.turn, Vec::new()))
            .collect::<Vec<_>>();
        resolve_turn(&mut model, &submissions).unwrap();
        assert_eq!(model.missions[0].objective, Icon::Colonize);

        model.map.get_mut(destination.id).owned = owned_on_arrival.then_some(player.id);
        model.missions[0].position = destination.position;
        let submissions = model
            .players
            .iter()
            .map(|candidate| TurnSubmission::new(candidate.id, model.turn, Vec::new()))
            .collect::<Vec<_>>();
        resolve_turn(&mut model, &submissions).unwrap();

        let target = model.map.get(destination.id);
        assert_eq!(target.owned, Some(player.id));
        assert_eq!(target.controlled, Some(player.id));
        assert_eq!(target.army.amount(&fighter), 3);
        assert_eq!(target.army.amount(&Unit::colony_ship()), usize::from(owned_on_arrival));
        for building in [
            Building::MetalMine,
            Building::CrystalMine,
            Building::DeuteriumSynthesizer,
            Building::Reactor,
        ] {
            assert_eq!(
                target.army.amount(&Unit::Building(building)),
                usize::from(!owned_on_arrival),
                "{building:?}"
            );
        }
        assert!(model.missions.is_empty());
        let report = model.players[0].reports.last().unwrap();
        assert_eq!(report.mission.objective, Icon::Colonize);
        assert_eq!(report.planet_colonized, !owned_on_arrival);
    }
}

#[test]
fn resolved_spy_and_destroy_missions_preserve_their_images_on_the_return_trip() {
    let mut model = started_model(2);
    let player = model.players[0].clone();
    let origin = model.map.get(player.home_planet).clone();
    let destination = model
        .map
        .planets
        .iter()
        .find(|planet| model.players.iter().all(|candidate| candidate.home_planet != planet.id))
        .unwrap()
        .clone();
    model.map.get_mut(destination.id).army = Army::new().into();

    let mut spy = Mission::new_with_id(
        51,
        model.turn as usize,
        player.id,
        &origin,
        &destination,
        Icon::Spy,
        Army::from([(Unit::probe(), 2)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    spy.position = destination.position;
    let mut destroy = Mission::new_with_id(
        52,
        model.turn as usize,
        player.id,
        &origin,
        &destination,
        Icon::Destroy,
        Army::from([(Unit::war_sun(), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    destroy.position = destination.position;
    model.missions.extend([spy, destroy]);

    let submissions = model
        .players
        .iter()
        .map(|candidate| TurnSubmission::new(candidate.id, model.turn, Vec::new()))
        .collect::<Vec<_>>();
    resolve_turn(&mut model, &submissions).unwrap();

    for (objective, image) in [(Icon::Spy, "mission spy"), (Icon::Destroy, "mission destroy")] {
        let returning = model
            .missions
            .iter()
            .find(|mission| mission.return_objective == Some(objective))
            .expect("the resolved mission should still be travelling home");
        assert_eq!(returning.objective, Icon::Deploy);
        assert_eq!(returning.image(&player), image);
    }
}

#[test]
fn mission_redirected_from_destroyed_destination_has_distinct_route_endpoints() {
    let mut model = started_model(2);
    let player = model.players[0].clone();
    let origin = model.map.get(player.home_planet).clone();
    let destination = model
        .map
        .planets
        .iter()
        .find(|planet| {
            !planet.is_moon()
                && model.players.iter().all(|candidate| candidate.home_planet != planet.id)
        })
        .unwrap()
        .clone();
    let mut mission = Mission::new_with_id(
        53,
        model.turn as usize,
        player.id,
        &origin,
        &destination,
        Icon::Attack,
        Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    mission.advance(&model.map);
    let position_before_redirect = mission.position;
    let redirect_turn = model.turn as usize + 1;

    model.map.get_mut(destination.id).destroy();
    check_mission(
        &mut mission,
        &model.map,
        redirect_turn,
        usize::MAX,
        Some(model.players[0].home_planet),
    );

    assert_eq!(mission.origin, destination.id);
    assert_eq!(mission.destination, origin.id);
    assert_ne!(mission.origin, mission.destination);
    assert_eq!(mission.position, position_before_redirect);
    assert_eq!(mission.send, redirect_turn);
    assert_eq!(mission.travel_turns, 0);
    assert_eq!(mission.objective, Icon::Deploy);
    assert!(!mission.jump_gate);
    model.turn += 1;
    model.missions.push(mission);
    model.validate().unwrap();
}

#[test]
fn end_of_turn_recheck_redirects_every_mission_from_a_destroyed_destination() {
    let mut model = started_model(2);
    let player = model.players[0].clone();
    let origin = model.map.get(player.home_planet).clone();
    let destination = model
        .map
        .planets
        .iter()
        .find(|planet| {
            !planet.is_moon()
                && model.players.iter().all(|candidate| candidate.home_planet != planet.id)
        })
        .unwrap()
        .clone();
    model.missions.extend((60..63).map(|id| {
        let mut mission = Mission::new_with_id(
            id,
            model.turn as usize,
            player.id,
            &origin,
            &destination,
            Icon::Attack,
            Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.advance(&model.map);
        mission
    }));
    let positions = model.missions.iter().map(|mission| mission.position).collect::<Vec<_>>();
    let redirect_turn = model.turn as usize + 1;
    model.turn += 1;
    model.map.get_mut(destination.id).destroy();

    check_missions(&mut model, redirect_turn).unwrap();

    assert_eq!(model.missions.len(), positions.len());
    for (mission, position) in model.missions.iter().zip(positions) {
        assert_eq!(mission.origin, destination.id);
        assert_eq!(mission.destination, origin.id);
        assert_eq!(mission.position, position);
        assert!(!model.map.get(mission.destination).is_destroyed);
    }
    model.validate().unwrap();
}

#[test]
fn command_relay_configuration_requires_owned_infrastructure() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let home = model.players[0].home_planet;
    let enemy_home = model.players[1].home_planet;
    let planet = model.map.get_mut(home);
    planet.army.insert(Unit::Building(Building::CommandRelay), 1);

    let preview = preview_commands(
        &model,
        player_id,
        &[TurnCommand::SetCommandRelay {
            planet_id: home,
            active: false,
        }],
    )
    .unwrap();
    assert!(!preview.map.get(home).command_relay_active);
    assert!(matches!(
        preview_commands(
            &model,
            player_id,
            &[TurnCommand::SetCommandRelay {
                planet_id: enemy_home,
                active: false,
            }]
        ),
        Err(GameError::InvalidCommand { .. })
    ));
}

#[test]
fn planetary_shield_overload_applies_once_then_cools_down_for_one_turn() {
    let mut model = started_model(2);
    let player_id = model.players[0].id;
    let home = model.players[0].home_planet;
    let enemy_home = model.players[1].home_planet;
    model.map.get_mut(home).army.insert(Unit::planetary_shield(), 2);
    let base_demand = model.players[0].energy_grid(&model.map).demand;
    let overload = TurnCommand::SetPlanetaryShieldOverload {
        planet_id: home,
        active: true,
    };

    let preview = preview_commands(&model, player_id, std::slice::from_ref(&overload)).unwrap();
    assert_eq!(preview.map.get(home).shield_overload, ShieldOverloadState::Overloaded);
    assert_eq!(preview.players[0].energy_grid(&preview.map).demand, base_demand + 3);
    let cancelled = preview_commands(
        &preview,
        player_id,
        &[TurnCommand::SetPlanetaryShieldOverload {
            planet_id: home,
            active: false,
        }],
    )
    .unwrap();
    assert_eq!(cancelled.map.get(home).shield_overload, ShieldOverloadState::Ready);

    assert!(preview_commands(
        &model,
        player_id,
        &[TurnCommand::SetPlanetaryShieldOverload {
            planet_id: enemy_home,
            active: true,
        }],
    )
    .is_err());

    let submissions = model
        .players
        .iter()
        .map(|player| {
            TurnSubmission::new(
                player.id,
                model.turn,
                if player.id == player_id {
                    vec![overload.clone()]
                } else {
                    Vec::new()
                },
            )
        })
        .collect::<Vec<_>>();
    resolve_turn(&mut model, &submissions).unwrap();
    assert_eq!(model.map.get(home).shield_overload, ShieldOverloadState::Cooldown);
    assert!(preview_commands(&model, player_id, std::slice::from_ref(&overload)).is_err());

    empty_turn(&mut model);
    assert_eq!(model.map.get(home).shield_overload, ShieldOverloadState::Ready);
    assert!(preview_commands(&model, player_id, &[overload]).is_ok());
}

#[test]
fn command_relay_spoof_threshold_is_five_probes_per_level_and_can_be_disabled() {
    let mut planet = Planet::new(0, "Relay".into(), Vec2::ZERO, false, 1.0);
    for level in 1..=Building::MAX_LEVEL {
        planet.army.insert(Unit::Building(Building::CommandRelay), level);
        assert!(!planet.command_relay_diverts(0));
        assert!(planet.command_relay_diverts(level * 5));
        assert!(!planet.command_relay_diverts(level * 5 + 1));
    }
    planet.command_relay_active = false;
    assert!(!planet.command_relay_diverts(5));
}

#[test]
fn command_relay_diverts_undersized_spies_before_combat_and_returns_every_probe() {
    for (probes, relay_level, active, diverted) in
        [(5, 1, true, true), (10, 2, true, true), (11, 2, true, false), (5, 2, false, false)]
    {
        let mut model = started_model(2);
        let attacker = model.players[0].id;
        let defender = model.players[1].id;
        let origin = model.players[0].home_planet;
        let destination = model.players[1].home_planet;
        let target = model.map.get_mut(destination);
        target.army = Army::from([
            (Unit::Building(Building::CommandRelay), relay_level),
            (Unit::Defense(Defense::RocketLauncher), 5),
        ])
        .into();
        target.command_relay_active = active;
        let defending_army = target.army.clone();

        let mut mission = Mission::new_with_id(
            9_000 + probes as u64,
            model.turn as usize,
            attacker,
            model.map.get(origin),
            model.map.get(destination),
            Icon::Spy,
            Army::from([(Unit::probe(), probes)]),
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = model.map.get(destination).position;
        model.missions.push(mission);
        empty_turn(&mut model);

        let attacker_report = model
            .player(attacker)
            .unwrap()
            .reports
            .last()
            .expect("attacker should receive the Spy report");
        let defender_report = model
            .player(defender)
            .unwrap()
            .reports
            .last()
            .expect("defender should retain the true report");
        assert_eq!(attacker_report.planet.owned.is_none(), diverted, "probes={probes}");
        assert_eq!(attacker_report.planet.army.is_empty(), diverted, "probes={probes}");
        assert_eq!(attacker_report.surviving_defender.is_empty(), diverted, "probes={probes}");
        assert_eq!(defender_report.planet.owned, Some(defender));
        assert_eq!(
            defender_report.planet.army.amount(&Unit::Building(Building::CommandRelay)),
            relay_level
        );
        if diverted {
            assert_eq!(attacker_report.scout_probes, probes);
            assert_eq!(attacker_report.surviving_attacker.amount(&Unit::probe()), probes);
            assert!(attacker_report.combat_report.is_none());
            assert_eq!(defender_report.scout_probes, probes);
            assert_eq!(defender_report.surviving_attacker.amount(&Unit::probe()), probes);
            assert!(defender_report.combat_report.is_none());
            assert_eq!(model.map.get(destination).army, defending_army);
            assert!(model.missions.iter().any(|mission| {
                mission.owner == attacker
                    && mission.return_objective == Some(Icon::Spy)
                    && mission.army.amount(&Unit::probe()) == probes
            }));
        }
    }
}

#[test]
/// Rejects incomplete snapshots and broken cross-references without partially loading them.
fn rejects_malformed_persisted_state() {
    let persisted = PersistedGame::new(started_model(2));
    let mut unknown_field = persisted.to_json().unwrap();
    unknown_field["removed_field"] = serde_json::json!(true);
    assert!(matches!(PersistedGame::from_json(unknown_field), Err(GameError::MalformedState(_))));

    let mut missing_rules_field = persisted.to_json().unwrap();
    missing_rules_field["state"]["rules"].as_object_mut().unwrap().remove("practice_mode");
    assert!(matches!(
        PersistedGame::from_json(missing_rules_field),
        Err(GameError::MalformedState(_))
    ));

    let mut missing_home = persisted.to_json().unwrap();
    missing_home["state"]["players"][0]["home_planet"] = serde_json::json!(u64::MAX);
    assert!(matches!(PersistedGame::from_json(missing_home), Err(GameError::MalformedState(_))));

    let mut duplicate_player = persisted.to_json().unwrap();
    duplicate_player["state"]["players"][1]["id"] = serde_json::json!(1);
    assert!(matches!(
        PersistedGame::from_json(duplicate_player),
        Err(GameError::MalformedState(_))
    ));

    let mut duplicate_color = persisted.to_json().unwrap();
    duplicate_color["state"]["players"][1]["color"] =
        duplicate_color["state"]["players"][0]["color"].clone();
    assert!(matches!(PersistedGame::from_json(duplicate_color), Err(GameError::MalformedState(_))));

    let mut with_report = started_model(2);
    let origin = with_report.map.get(with_report.players[0].home_planet).clone();
    let destination = with_report.map.get(with_report.players[1].home_planet).clone();
    let mission = Mission::new_with_id(
        7,
        1,
        1,
        &origin,
        &destination,
        Icon::Attack,
        Army::new(),
        BombingRaid::None,
        false,
        false,
        None,
    );
    with_report.players[0].push_report(MissionReport {
        id: 7,
        turn: 1,
        surviving_defender: destination.army.clone(),
        destination_owned: destination.owned,
        destination_controlled: destination.controlled,
        ..empty_report(mission, destination.clone())
    });
    let mut invalid_report = PersistedGame::new(with_report.clone()).to_json().unwrap();
    invalid_report["state"]["players"][0]["reports"][0]["mission"]["destination"] =
        serde_json::json!(u64::MAX);
    assert!(matches!(PersistedGame::from_json(invalid_report), Err(GameError::MalformedState(_))));

    let mut incomplete_report = PersistedGame::new(with_report).to_json().unwrap();
    incomplete_report["state"]["players"][0]["reports"][0]["mission"]
        .as_object_mut()
        .unwrap()
        .remove("return_objective");
    assert!(matches!(
        PersistedGame::from_json(incomplete_report),
        Err(GameError::MalformedState(_))
    ));
}

#[test]
fn rejects_nonfinite_world_geometry_and_invalid_map_bounds() {
    let model = started_model(2);
    for position in [Vec2::new(f32::NAN, 0.0), Vec2::new(0.0, f32::INFINITY)] {
        let mut invalid = model.clone();
        invalid.map.planets[0].position = position;
        assert!(matches!(invalid.validate(), Err(GameError::MalformedState(_))));
    }
    for (min, max) in [
        (Vec2::ZERO, Vec2::ZERO),
        (Vec2::ONE, Vec2::ZERO),
        (Vec2::ZERO, Vec2::splat(f32::INFINITY)),
        (Vec2::splat(-f32::MAX), Vec2::splat(f32::MAX)),
    ] {
        let mut invalid = model.clone();
        invalid.map.rect.min = min;
        invalid.map.rect.max = max;
        assert!(matches!(invalid.validate(), Err(GameError::MalformedState(_))));
    }
    let mut wire = PersistedGame::new(model).to_json().unwrap();
    wire["state"]["map"]["planets"][0]["position"] = serde_json::json!([1e100, 0.0]);
    assert!(PersistedGame::from_json(wire).is_err());
}

#[test]
fn missing_submission_errors_are_in_stable_player_order() {
    let mut model = started_model(4);
    for _ in 0..16 {
        assert_eq!(resolve_turn(&mut model, &[]), Err(GameError::MissingSubmission(1)));
    }
}

#[test]
fn exhausted_turn_counter_fails_without_changing_state() {
    let mut model = started_model(2);
    model.turn = u64::MAX;
    let before = serde_json::to_vec(&model).unwrap();
    let submissions = vec![
        TurnSubmission::new(1, model.turn, vec![]),
        TurnSubmission::new(2, model.turn, vec![]),
    ];
    assert!(matches!(resolve_turn(&mut model, &submissions), Err(GameError::MalformedState(_))));
    assert_eq!(serde_json::to_vec(&model).unwrap(), before);
}

#[test]
fn laboratory_preview_uses_exact_large_balance_output() {
    let mut model = started_model(2);
    let moon = model.map.moons()[0].id;
    model.map.get_mut(moon).controlled = Some(1);
    model.map.get_mut(moon).army.insert(Unit::Building(Building::Laboratory), 5);
    let amount = 16_777_219;
    model.players[0].resources = Resources::new(amount, 0, 0);
    let preview = preview_commands(
        &model,
        1,
        &[TurnCommand::ConvertResources {
            planet_id: moon,
            from: ResourceName::Metal,
            to: ResourceName::Crystal,
            amount,
        }],
    )
    .unwrap();
    assert_eq!(preview.players[0].resources, Resources::new(0, amount, 0));
    assert_eq!(model.players[0].resources, Resources::new(amount, 0, 0));
}

#[test]
/// Turn submissions require the complete current wire shape.
fn rejects_incomplete_or_extended_turn_submissions() {
    let submission = TurnSubmission::new(1, 1, Vec::new());
    let mut missing = serde_json::to_value(&submission).unwrap();
    missing.as_object_mut().unwrap().remove("generation");
    assert!(serde_json::from_value::<TurnSubmission>(missing).is_err());

    let mut extended = serde_json::to_value(submission).unwrap();
    extended["removed_field"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TurnSubmission>(extended).is_err());
}

#[test]
/// Player colors are mandatory in every persisted snapshot.
fn rejects_players_without_colors() {
    let mut json = PersistedGame::new(started_model(4)).to_json().unwrap();
    for player in json["state"]["players"].as_array_mut().unwrap() {
        player.as_object_mut().unwrap().remove("color");
    }

    assert!(matches!(PersistedGame::from_json(json), Err(GameError::MalformedState(_))));
}

#[test]
/// Losing the final opposing home world completes the match with one stable winner.
fn resolution_completes_game() {
    let mut model = started_model(2);
    let defeated_home = model.players[1].home_planet;
    let planet = model.map.get_mut(defeated_home);
    planet.owned = Some(1);
    planet.controlled = Some(1);
    model.players[1].spectator = true;
    let submissions = model
        .players
        .iter()
        .filter(|player| !player.spectator)
        .map(|player| TurnSubmission::new(player.id, model.turn, Vec::new()))
        .collect::<Vec<_>>();

    let result = resolve_turn(&mut model, &submissions).unwrap();
    assert!(result.finished);
    assert_eq!(result.winner, Some(1));
    assert_eq!(model.status, MatchStatus::Finished);
}

fn give_territory(model: &mut GameModel, owner: PlayerId, count: usize) {
    let homes = model.players.iter().map(|player| player.home_planet).collect::<HashSet<_>>();
    let home = model.player(owner).unwrap().home_planet;
    model.map.get_mut(home).controlled = Some(owner);
    let ids = model
        .map
        .planets
        .iter()
        .filter(|planet| !planet.is_moon() && !planet.is_destroyed && !homes.contains(&planet.id))
        .map(|planet| planet.id)
        .take(count - 1)
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), count - 1);
    for id in ids {
        model.map.get_mut(id).controlled = Some(owner);
    }
}

fn empty_turn(model: &mut GameModel) -> TurnResult {
    let submissions = model
        .players
        .iter()
        .filter(|player| !player.spectator)
        .map(|player| TurnSubmission::new(player.id, model.turn, vec![]))
        .collect::<Vec<_>>();
    resolve_turn(model, &submissions).unwrap()
}

#[test]
fn joint_attack_synchronizes_fleets_and_stations_surviving_supporters_as_protection() {
    let mut model = started_model(3);
    let leader_origin = model.player(1).unwrap().home_planet;
    let supporter_origin = model.player(2).unwrap().home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let target_position = Vec2::ZERO;
    model.map.get_mut(target).position = target_position;
    model.map.get_mut(target).controlled = Some(3);
    model.map.get_mut(target).army.clear();
    set_protection_permission_immediately(&mut model, 3, target, 1, true).unwrap();
    model
        .map
        .get_mut(target)
        .army
        .dock_protector(1, Army::from([(Unit::Ship(Ship::LightFighter), 2)]));
    assert!(model.map.get(target).is_protected_by(1));
    assert!(model.map.get(target).blocks_hostile_action_by(1));
    model.map.get_mut(target).protection_permissions.insert(2);
    assert!(model.map.get(target).allows_protection(2));
    assert!(!model.map.get(target).is_protected_by(2));
    model.map.get_mut(leader_origin).position = target_position + Vec2::X * Planet::SIZE;
    model.map.get_mut(supporter_origin).position = target_position + Vec2::X * Planet::SIZE * 12.0;
    model.map.get_mut(leader_origin).army.insert(Unit::Ship(Ship::LightFighter), 4);
    model.map.get_mut(supporter_origin).army.insert(Unit::Ship(Ship::LightFighter), 3);
    for participant in &mut model.players {
        participant.resources.deuterium = 100_000;
    }

    let joint = TurnCommand::SendJointMission {
        attack_id: 77,
        mission_id: 7_700,
        destination: target,
        objective: Icon::Attack,
        bombing: BombingRaid::None,
        combat_probes: false,
        contributions: vec![
            JointAttackContribution {
                player_id: 1,
                origin: leader_origin,
                army: Army::from([(Unit::Ship(Ship::LightFighter), 4)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
            JointAttackContribution {
                player_id: 2,
                origin: supporter_origin,
                army: Army::from([(Unit::Ship(Ship::LightFighter), 3)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
        ],
    };
    assert!(preview_commands(&model, 1, std::slice::from_ref(&joint)).is_err());
    set_protection_permission_immediately(&mut model, 3, target, 1, false).unwrap();
    assert!(model.map.get(target).is_protected_by(1));
    assert!(!model.map.get(target).blocks_hostile_action_by(1));
    let mut same_world_launch = joint.clone();
    if let TurnCommand::SendJointMission {
        contributions,
        ..
    } = &mut same_world_launch
    {
        contributions[0].origin = target;
        contributions[0].army = Army::from([(Unit::Ship(Ship::LightFighter), 1)]);
    }
    assert!(preview_commands(&model, 1, &[same_world_launch]).is_err());
    let turn = model.turn;
    assert!(preview_commands(&model, 1, &[joint.clone(), joint.clone()]).is_err());
    let mut conflicting_bombing = joint.clone();
    if let TurnCommand::SendJointMission {
        contributions,
        ..
    } = &mut conflicting_bombing
    {
        contributions[1].bombing = BombingRaid::Industrial;
    }
    assert!(matches!(
        preview_commands(&model, 1, &[conflicting_bombing]),
        Err(GameError::InvalidCommand { reason, .. })
            if reason.contains("leader's bombing objective")
    ));
    let mut unavailable = joint.clone();
    if let TurnCommand::SendJointMission {
        contributions,
        ..
    } = &mut unavailable
    {
        contributions[1].army.insert(Unit::Ship(Ship::LightFighter), 4);
    }
    assert!(matches!(
        preview_commands(&model, 1, &[unavailable]),
        Err(GameError::InvalidCommand { reason, .. })
            if reason.contains("player 2 selected 4 Light Fighters")
                && reason.contains("only 3 available")
    ));
    let launch_preview = preview_commands(&model, 1, std::slice::from_ref(&joint)).unwrap();
    assert!(launch_preview.map.get(target).allows_protection(2));
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, turn, vec![joint]),
            TurnSubmission::new(2, turn, Vec::new()),
            TurnSubmission::new(3, turn, Vec::new()),
        ],
    )
    .unwrap();
    assert!(model.map.get(target).allows_protection(2));

    let joint_fleets = model
        .missions
        .iter()
        .filter(|mission| mission.joint_attack.as_ref().is_some_and(|attack| attack.id == 77))
        .collect::<Vec<_>>();
    assert_eq!(joint_fleets.len(), 2);
    assert_eq!(
        joint_fleets[0].joint_attack.as_ref().unwrap().arrival_turn,
        joint_fleets[1].joint_attack.as_ref().unwrap().arrival_turn
    );
    let arrival_turn = joint_fleets[0].joint_attack.as_ref().unwrap().arrival_turn;
    for mission in &joint_fleets {
        assert_eq!(mission.send, turn as usize);
        assert_eq!(mission.travel_turns, 1);
        assert_ne!(mission.position, model.map.get(target).position);
        assert!(mission.next_turn_movement(&model.map) > 0.0);
    }

    for _ in 0..16 {
        if model.map.get(target).controlled == Some(1) {
            break;
        }
        assert!(model.turn < arrival_turn as u64);
        assert!(model.map.get(target).allows_protection(2));
        empty_turn(&mut model);
    }
    assert_eq!(model.turn, arrival_turn as u64);
    let conquered = model.map.get(target);
    assert_eq!(conquered.controlled, Some(1));
    assert!(conquered.allows_protection(2));
    assert_eq!(
        conquered.army.protector(2).map_or(0, |army| army.amount(&Unit::Ship(Ship::LightFighter))),
        3
    );
    let report = model.player(2).unwrap().reports.last().unwrap();
    assert_eq!(report.attacker_players(), vec![1, 2]);
    assert_eq!(report.winner(), Some(1));
    assert_eq!(report.status(model.player(2).unwrap()), "victory");
}

#[test]
fn joint_attack_revokes_protection_only_after_the_battle() {
    let mut model = started_model(3);
    model.rules.space_fauna_percent = 0;
    let leader_origin = model.player(1).unwrap().home_planet;
    let supporter_origin = model.player(2).unwrap().home_planet;
    let target = model.player(3).unwrap().home_planet;
    let fighter = Unit::Ship(Ship::LightFighter);
    set_protection_permission_immediately(&mut model, 3, target, 1, true).unwrap();
    set_protection_permission_immediately(&mut model, 3, target, 2, true).unwrap();
    model.map.get_mut(leader_origin).army.insert(fighter, 1);
    model.map.get_mut(supporter_origin).army.insert(fighter, 1);
    model.map.get_mut(target).army.insert(Unit::war_sun(), 100);
    for participant in &mut model.players {
        participant.resources.deuterium = 100_000;
    }

    let turn = model.turn;
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(
                1,
                turn,
                vec![TurnCommand::SendJointMission {
                    attack_id: 78,
                    mission_id: 7_800,
                    destination: target,
                    objective: Icon::Attack,
                    bombing: BombingRaid::None,
                    combat_probes: false,
                    contributions: vec![
                        JointAttackContribution {
                            player_id: 1,
                            origin: leader_origin,
                            army: Army::from([(fighter, 1)]),
                            bombing: BombingRaid::None,
                            combat_probes: false,
                            battle_plan: Default::default(),
                        },
                        JointAttackContribution {
                            player_id: 2,
                            origin: supporter_origin,
                            army: Army::from([(fighter, 1)]),
                            bombing: BombingRaid::None,
                            combat_probes: false,
                            battle_plan: Default::default(),
                        },
                    ],
                }],
            ),
            TurnSubmission::new(2, turn, Vec::new()),
            TurnSubmission::new(3, turn, Vec::new()),
        ],
    )
    .unwrap();

    assert!(model.map.get(target).allows_protection(1));
    assert!(model.map.get(target).allows_protection(2));
    let arrival_turn = model
        .missions
        .iter()
        .find_map(|mission| mission.joint_attack.as_ref().map(|attack| attack.arrival_turn))
        .unwrap();
    while model.turn < arrival_turn as u64 {
        assert!(model.map.get(target).allows_protection(1));
        assert!(model.map.get(target).allows_protection(2));
        empty_turn(&mut model);
    }

    assert_eq!(model.map.get(target).controlled, Some(3));
    assert!(!model.map.get(target).allows_protection(1));
    assert!(!model.map.get(target).allows_protection(2));
}

#[test]
fn practice_boost_precedes_joint_attack_fleet_reservations() {
    let mut model = GameModel::new(
        [17; 32],
        GameRules {
            player_count: 3,
            practice_mode: true,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let leader_origin = model.player(1).unwrap().home_planet;
    let supporter_origin = model.player(2).unwrap().home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let probes = Unit::Ship(Ship::Probe);
    let fighter = Unit::Ship(Ship::LightFighter);
    model.map.get_mut(leader_origin).army.clear();
    model.map.get_mut(leader_origin).army.insert(probes, 3);
    model.map.get_mut(leader_origin).army.insert(fighter, 1);
    model.map.get_mut(supporter_origin).army.clear();
    model.map.get_mut(supporter_origin).army.insert(fighter, 1);
    for player in &mut model.players {
        player.resources.deuterium = 100_000;
    }

    let joint = TurnCommand::SendJointMission {
        attack_id: 78,
        mission_id: 7_800,
        destination: target,
        objective: Icon::Attack,
        bombing: BombingRaid::None,
        combat_probes: true,
        contributions: vec![
            JointAttackContribution {
                player_id: 1,
                origin: leader_origin,
                army: Army::from([(probes, 6), (fighter, 1)]),
                bombing: BombingRaid::None,
                combat_probes: true,
                battle_plan: Default::default(),
            },
            JointAttackContribution {
                player_id: 2,
                origin: supporter_origin,
                army: Army::from([(probes, 3), (fighter, 1)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
        ],
    };
    // Reproduce Local Practice with the allied launch frozen before its leader and contributor
    // save their independent shortcuts. The selected player's preview must include both drafts.
    let commands = vec![joint.clone(), TurnCommand::PracticeBoost];
    assert!(preview_commands_with_allied_launches(&model, 1, &commands, &[], None).is_err());
    let boosts = BTreeMap::from([(2, 1)]);
    let preview =
        preview_commands_with_allied_launches(&model, 1, &commands, &[], Some(&boosts)).unwrap();
    assert_eq!(preview.map.get(leader_origin).army.amount(&probes), 0);
    assert_eq!(
        preview
            .missions
            .iter()
            .find(|mission| mission.owner == 1 && mission.joint_attack.is_some())
            .unwrap()
            .army
            .amount(&probes),
        6
    );
    assert_eq!(
        preview
            .missions
            .iter()
            .find(|mission| mission.owner == 2 && mission.joint_attack.is_some())
            .unwrap()
            .army
            .amount(&probes),
        3
    );

    let turn = model.turn;
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, turn, commands),
            TurnSubmission::new(2, turn, vec![TurnCommand::PracticeBoost]),
            TurnSubmission::new(3, turn, Vec::new()),
        ],
    )
    .unwrap();
}

#[test]
fn joint_attack_report_remains_valid_when_a_supporter_is_destroyed_in_transit() {
    let mut model = started_model(4);
    let leader_origin = model.player(1).unwrap().home_planet;
    let supporter_origin = model.player(2).unwrap().home_planet;
    let lost_supporter_origin = model.player(3).unwrap().home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let fighter = Unit::Ship(Ship::LightFighter);
    model.map.get_mut(leader_origin).army.insert(fighter, 1);
    model.map.get_mut(supporter_origin).army.insert(fighter, 1);
    model.map.get_mut(lost_supporter_origin).army.insert(fighter, 1);
    for player in &mut model.players {
        player.resources.deuterium = 100_000;
    }
    let attack_id = 79;
    let command = TurnCommand::SendJointMission {
        attack_id,
        mission_id: 7_900,
        destination: target,
        objective: Icon::Attack,
        bombing: BombingRaid::None,
        combat_probes: false,
        contributions: vec![
            JointAttackContribution {
                player_id: 1,
                origin: leader_origin,
                army: Army::from([(fighter, 1)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
            JointAttackContribution {
                player_id: 2,
                origin: supporter_origin,
                army: Army::from([(fighter, 1)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
            JointAttackContribution {
                player_id: 3,
                origin: lost_supporter_origin,
                army: Army::from([(fighter, 1)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
        ],
    };
    let turn = model.turn;
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, turn, vec![command]),
            TurnSubmission::new(2, turn, Vec::new()),
            TurnSubmission::new(3, turn, Vec::new()),
            TurnSubmission::new(4, turn, Vec::new()),
        ],
    )
    .unwrap();

    // Space-fauna combat can remove one independently travelling contingent before rendezvous.
    model.missions.retain(|mission| {
        !mission
            .joint_attack
            .as_ref()
            .is_some_and(|attack| attack.id == attack_id && mission.owner == 3)
    });
    for contingent in model.missions.iter_mut().filter(|mission| {
        mission.joint_attack.as_ref().is_some_and(|attack| attack.id == attack_id)
    }) {
        let attack = contingent.joint_attack.as_mut().unwrap();
        attack.arrival_turn = contingent.send.saturating_add(contingent.travel_turns);
    }

    empty_turn(&mut model);

    let report = model
        .player(1)
        .unwrap()
        .reports
        .iter()
        .find(|report| {
            report.mission.joint_attack.as_ref().is_some_and(|attack| attack.id == attack_id)
        })
        .unwrap();
    let attack = report.mission.joint_attack.as_ref().unwrap();
    assert_eq!(attack.attackers.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(attack.origins.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(attack.combat_orders.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
    model.validate().unwrap();
}

#[test]
fn territory_target_uses_surviving_planets_and_starting_players_and_rounds_up() {
    for (players, expected, expected_after_destruction) in [(2, 15, 8), (3, 20, 10), (4, 25, 13)] {
        let mut model = started_model(players);
        assert_eq!(model.planets_to_win(), expected);
        model.players[0].spectator = true;
        assert_eq!(model.planets_to_win(), expected);

        let homes = model.players.iter().map(|player| player.home_planet).collect::<HashSet<_>>();
        let destroyed = model
            .map
            .planets
            .iter()
            .filter(|planet| !planet.is_moon() && !homes.contains(&planet.id))
            .map(|planet| planet.id)
            .take(usize::from(players) * 5)
            .collect::<Vec<_>>();
        assert_eq!(destroyed.len(), usize::from(players) * 5);
        for id in destroyed {
            model.map.get_mut(id).destroy();
        }
        assert_eq!(model.planets_to_win(), expected_after_destruction);
    }
    let mut model = started_model(4);
    model.map.planets =
        model.map.planets.into_iter().filter(|planet| !planet.is_moon()).take(30).collect();
    assert_eq!(model.planets_to_win(), 19);
}

#[test]
fn destroying_half_the_planets_halves_the_territorial_threshold() {
    let mut model = started_model(2);
    let homes = model.players.iter().map(|player| player.home_planet).collect::<HashSet<_>>();
    let destroyed = model
        .map
        .planets
        .iter()
        .filter(|planet| !planet.is_moon() && !homes.contains(&planet.id))
        .map(|planet| planet.id)
        .take(10)
        .collect::<Vec<_>>();
    assert_eq!(destroyed.len(), 10);
    for id in destroyed {
        model.map.get_mut(id).destroy();
    }

    assert_eq!(model.planets_to_win(), 8);
    give_territory(&mut model, 2, 7);
    assert_eq!(model.territorial_winner(), None);
    give_territory(&mut model, 2, 8);
    assert_eq!(model.territorial_winner(), Some(2));
}

#[test]
fn senate_levels_scale_with_galaxy_size_and_the_ownership_setting() {
    let mut model = GameModel::new(
        [93; 32],
        GameRules {
            planets_per_player: 20,
            player_count: 4,
            ..GameRules::default()
        },
    )
    .unwrap();
    let player_id = model.players[0].id;
    let home = model.players[0].home_planet;
    let total = model.map.planets().len();
    assert_eq!(total, 80);
    model.map.get_mut(home).army.insert(Unit::Building(Building::Senate), 5);

    for (percent, senate_levels, expected_limit) in [(25, 5, 25), (35, 5, 33), (50, 5, 45)] {
        model.rules.colonizable_percent = percent;
        assert_eq!(Player::senate_level_limit(&model.map, percent), senate_levels);
        assert_eq!(colony_limit(&model, player_id).unwrap(), expected_limit);
    }
}

#[test]
fn senate_level_cap_increases_with_available_colonies() {
    for (players, planets_per_player, colonizable_percent, expected) in [
        (2, 5, 25, 1),
        (2, 10, 25, 1),
        (2, 10, 50, 2),
        (2, 20, 35, 3),
        (3, 10, 50, 3),
        (4, 10, 35, 3),
        (4, 10, 50, 5),
        (4, 20, 25, 5),
        (4, 20, 50, 5),
    ] {
        let model = GameModel::new(
            [players; 32],
            GameRules {
                planets_per_player,
                colonizable_percent,
                player_count: players,
                ..GameRules::default()
            },
        )
        .unwrap();
        assert_eq!(
            Player::senate_level_limit(&model.map, colonizable_percent),
            expected,
            "{players} players, {planets_per_player} planets per player, {colonizable_percent}% colonizable"
        );
    }
}

#[test]
fn only_offered_colonization_percentages_are_valid() {
    for percent in [25, 35, 50] {
        assert!(GameRules {
            colonizable_percent: percent,
            ..GameRules::default()
        }
        .validate()
        .is_ok());
    }
    for percent in [1, 34, 100] {
        assert!(GameRules {
            colonizable_percent: percent,
            ..GameRules::default()
        }
        .validate()
        .is_err());
    }
}

#[test]
fn territory_wins_on_threshold_without_eliminating_opponents_and_survives_save() {
    for players in 2..=4 {
        let mut model = started_model(players);
        let owner = u64::from(players); // Winner must not default to the first surviving player.
        let target = model.planets_to_win();
        give_territory(&mut model, owner, target - 1);
        assert!(!empty_turn(&mut model).finished);
        give_territory(&mut model, owner, target);
        let result = empty_turn(&mut model);
        assert_eq!(result.winner, Some(owner));
        assert!(result.finished);
        assert!(model.players.iter().all(|player| player.spectator));
        assert!(model.players.iter().all(|player| player.owns(model.map.get(player.home_planet))));
        let loaded =
            PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap()).unwrap();
        assert_eq!(loaded.state.winner(), Some(owner));
    }
}

#[test]
fn two_player_local_practice_uses_the_normal_territorial_victory_condition() {
    let mut model = GameModel::new(
        [92; 32],
        GameRules {
            player_count: 2,
            practice_mode: true,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let target = model.planets_to_win();
    give_territory(&mut model, 2, target);

    let result = empty_turn(&mut model);

    assert!(result.finished);
    assert_eq!(result.winner, Some(2));
}

#[test]
fn moons_destroyed_worlds_and_eliminated_empires_cannot_supply_victory() {
    let mut model = started_model(2);
    let target = model.planets_to_win();
    give_territory(&mut model, 2, target - 1);
    for moon in model.map.planets.iter_mut().filter(|planet| planet.is_moon()) {
        moon.controlled = Some(2);
    }
    assert_eq!(model.territorial_winner(), None);
    give_territory(&mut model, 2, target);
    let id = model
        .map
        .planets
        .iter()
        .find(|p| p.controlled == Some(2) && p.owned.is_none() && !p.is_moon())
        .unwrap()
        .id;
    model.map.get_mut(id).is_destroyed = true;
    assert_eq!(model.territorial_winner(), None);
    model.map.get_mut(id).is_destroyed = false;
    let home = model.players[1].home_planet;
    model.map.get_mut(home).owned = None;
    model.players[1].spectator = true;
    assert_eq!(empty_turn(&mut model).winner, Some(1));
}

#[test]
fn accelerated_arrival_resolves_on_the_displayed_turn() {
    let mut model = started_model(2);
    model.rules.space_fauna_percent = 0;
    let origin = model.players[0].home_planet;
    let destination =
        model.map.planets.iter().find(|p| !p.is_moon() && p.controlled.is_none()).unwrap().id;
    model.map.get_mut(origin).position = Vec2::ZERO;
    let unit = Unit::Ship(Ship::LightFighter);
    model.map.get_mut(destination).position = Vec2::X * Planet::SIZE * (unit.speed() * 8.0 + 1.4);
    model.missions.push(Mission::new_with_id(
        1,
        1,
        1,
        model.map.get(origin),
        model.map.get(destination),
        Icon::Attack,
        Army::from([(unit, 1)]),
        BombingRaid::None,
        false,
        false,
        None,
    ));
    for remaining in (1..=4).rev() {
        assert_eq!(model.missions[0].duration(&model.map), remaining);
        empty_turn(&mut model);
        if remaining > 1 {
            assert_eq!(model.map.get(destination).controlled, None);
            model = PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap())
                .unwrap()
                .state;
        }
    }
    assert!(model.missions.is_empty());
    assert_eq!(model.map.get(destination).controlled, Some(1));
}

#[test]
fn territorial_victory_waits_for_all_arriving_attacks() {
    for take_home in [false, true] {
        let mut model = started_model(2);
        let target = model.planets_to_win();
        give_territory(&mut model, 2, target);
        assert_eq!(model.territorial_winner(), Some(2));
        let destination = if take_home {
            model.players[1].home_planet
        } else {
            model
                .map
                .planets
                .iter()
                .find(|p| !p.is_moon() && p.controlled == Some(2) && p.owned.is_none())
                .unwrap()
                .id
        };
        model.map.get_mut(destination).army.clear();
        let origin = model.players[0].home_planet;
        let mut mission = Mission::new_with_id(
            1,
            1,
            1,
            model.map.get(origin),
            model.map.get(destination),
            Icon::Attack,
            Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = model.map.get(destination).position;
        model.missions.push(mission);
        let result = empty_turn(&mut model);
        assert_eq!(result.winner, take_home.then_some(1));
        assert_eq!(result.finished, take_home);
    }
}

fn resolve_mutual_home_attacks(player_count: u8, objectives: [Icon; 2]) -> (GameModel, TurnResult) {
    let mut model = started_model(player_count);
    let homes = model.players.iter().take(2).map(|player| player.home_planet).collect::<Vec<_>>();
    for home in &homes {
        let planet = model.map.get_mut(*home);
        planet.army.clear();
        planet.diameter = 1_000;
    }
    for (index, attacker) in model.players.iter().take(2).enumerate() {
        let destination = model.map.get(homes[1 - index]);
        let objective = objectives[index];
        let army = if objective == Icon::Destroy {
            Army::from([(Unit::war_sun(), 100)])
        } else {
            Army::from([(Unit::Ship(Ship::LightFighter), 1)])
        };
        let mut mission = Mission::new_with_id(
            index as u64 + 1,
            model.turn as usize,
            attacker.id,
            model.map.get(attacker.home_planet),
            destination,
            objective,
            army,
            BombingRaid::None,
            false,
            false,
            None,
        );
        mission.position = destination.position;
        model.missions.push(mission);
    }
    let result = empty_turn(&mut model);
    (model, result)
}

#[test]
fn simultaneous_home_conquests_and_destructions_finish_in_a_draw() {
    for objectives in [
        [Icon::Attack, Icon::Attack],
        [Icon::Destroy, Icon::Destroy],
        [Icon::Attack, Icon::Destroy],
    ] {
        let (model, result) = resolve_mutual_home_attacks(2, objectives);
        let homes = model.players.iter().map(|player| player.home_planet).collect::<Vec<_>>();
        assert!(result.finished, "{objectives:?}");
        assert_eq!(result.winner, None, "{objectives:?}");
        assert_eq!(model.status, MatchStatus::Finished);
        for (index, objective) in objectives.into_iter().enumerate() {
            let destination = model.map.get(homes[1 - index]);
            assert_eq!(destination.is_destroyed, objective == Icon::Destroy);
            assert_eq!(destination.owned, None);
        }
        assert!(model.players.iter().all(|player| player.spectator));

        let loaded =
            PersistedGame::from_json(PersistedGame::new(model).to_json().unwrap()).unwrap();
        assert_eq!(loaded.state.winner(), None);
    }
}

#[test]
fn mutual_home_losses_leave_other_players_in_control_of_the_result() {
    for player_count in [3, 4] {
        for objectives in [
            [Icon::Attack, Icon::Attack],
            [Icon::Destroy, Icon::Destroy],
            [Icon::Attack, Icon::Destroy],
        ] {
            let (model, result) = resolve_mutual_home_attacks(player_count, objectives);
            assert!(model.players[0].spectator && model.players[1].spectator);
            if player_count == 3 {
                assert!(result.finished, "{objectives:?}");
                assert_eq!(result.winner, Some(model.players[2].id));
                assert_eq!(model.status, MatchStatus::Finished);
                assert_eq!(model.winner(), Some(model.players[2].id));
            } else {
                assert!(!result.finished, "{objectives:?}");
                assert_eq!(result.winner, None);
                assert_eq!(model.status, MatchStatus::Active);
                assert!(model.players[2..].iter().all(|player| !player.spectator));
            }
        }
    }
}

#[test]
fn destroyed_home_planets_finish_in_a_draw() {
    let mut model = started_model(2);
    let homes = model.players.iter().map(|player| player.home_planet).collect::<Vec<_>>();
    for home in homes {
        model.map.get_mut(home).destroy();
    }

    advance_simulation(&mut model).unwrap();
    model.validate().unwrap();
    assert_eq!(model.status, MatchStatus::Finished);
    assert_eq!(model.winner(), None);
}

#[test]
fn orbital_railgun_range_deuterium_cost_and_once_per_turn_limit_are_enforced() {
    let mut model = started_model(2);
    let origin = model.players[0].home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    model.players[0].resources = Resources::new(1_000, 1_000, 1_000);
    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(target).position = origin_position + Vec2::X * Planet::SIZE * 3.0;
    let fire = TurnCommand::FireOrbitalRailguns {
        target,
    };
    assert!(preview_commands(&model, 1, std::slice::from_ref(&fire)).is_err());

    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 2);
    model.players[0].resources.deuterium = 999;
    assert!(preview_commands(&model, 1, std::slice::from_ref(&fire)).is_err());
    model.players[0].resources.deuterium = 1_000;
    assert!(
        model.players[0].energy_grid(&model.map).balance()
            < ORBITAL_RAILGUN_FIRE_ENERGY_COST as i128,
        "the test must exercise firing through an Energy shortage"
    );
    let preview = preview_commands(&model, 1, std::slice::from_ref(&fire)).unwrap();
    assert_eq!(orbital_railgun_fire_cost(1), Resources::new(0, 0, 1_000));
    assert_eq!(ORBITAL_RAILGUN_FIRE_ENERGY_COST, 5);
    assert_eq!(preview.players[0].resources, Resources::new(1_000, 1_000, 0));
    assert!(preview_commands(&model, 1, &[fire.clone(), fire]).is_err());
    assert!(preview_commands(
        &model,
        2,
        &[TurnCommand::FireOrbitalRailguns {
            target,
        }]
    )
    .is_err());

    let firing_income = model.players[0]
        .energy_grid(&model.map)
        .with_action_demand(orbital_railgun_fire_energy_cost(1))
        .scale_resources(model.players[0].raw_resource_production(&model.map));
    let submissions = vec![
        TurnSubmission::new(
            1,
            model.turn,
            vec![TurnCommand::FireOrbitalRailguns {
                target,
            }],
        ),
        TurnSubmission::new(2, model.turn, Vec::new()),
    ];
    resolve_turn(&mut model, &submissions).unwrap();
    assert_eq!(model.players[0].resources, Resources::new(1_000, 1_000, 0) + firing_income);
}

#[test]
fn orbital_attack_immediately_revokes_protection_rights() {
    let mut model = started_model(3);
    let target = model.players[0].home_planet;
    let origin = model.players[1].home_planet;
    set_protection_permission_immediately(&mut model, 1, target, 2, true).unwrap();
    let target_position = model.map.get(target).position;
    model.map.get_mut(origin).position = target_position + Vec2::X * Planet::SIZE;
    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    model.players[1].resources.deuterium = 1_000;

    let preview = preview_commands(
        &model,
        2,
        &[TurnCommand::FireOrbitalRailguns {
            target,
        }],
    )
    .unwrap();

    assert!(!preview.map.get(target).allows_protection(2));
    assert!(model.map.get(target).allows_protection(2));
}

#[test]
fn orbital_railguns_can_target_moons() {
    let mut model = started_model(2);
    let origin = model.players[0].home_planet;
    let target = model.map.moons()[0].id;
    let origin_position = model.map.get(origin).position;
    let moon = model.map.get_mut(target);
    moon.owned = None;
    moon.controlled = None;
    moon.position = origin_position + Vec2::X * Planet::SIZE;
    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    model.map.get_mut(origin).army.insert(Unit::Building(Building::Reactor), Building::MAX_LEVEL);
    model
        .map
        .get_mut(origin)
        .army
        .insert(Unit::Building(Building::TidalGenerator), Building::MAX_LEVEL);
    model.players[0].resources = Resources::new(1_000, 1_000, 1_000);

    let preview = preview_commands(
        &model,
        1,
        &[TurnCommand::FireOrbitalRailguns {
            target,
        }],
    )
    .unwrap();

    assert_eq!(preview.orbital_strikes[0].target, target);

    let submissions = vec![
        TurnSubmission::new(
            1,
            model.turn,
            vec![TurnCommand::FireOrbitalRailguns {
                target,
            }],
        ),
        TurnSubmission::new(2, model.turn, Vec::new()),
    ];
    resolve_turn(&mut model, &submissions).unwrap();
    assert_eq!(model.orbital_strikes[0].target, target);
    let saved = PersistedGame::new(model).to_json().unwrap();
    assert!(PersistedGame::from_json(saved).is_ok());
}

#[test]
fn orbital_railguns_combine_by_target_and_persist_the_public_outcome() {
    let mut model = started_model(2);
    let worlds = model
        .map
        .planets
        .iter()
        .filter(|planet| !planet.is_moon() && planet.owned.is_none())
        .map(|planet| planet.id)
        .take(2)
        .collect::<Vec<_>>();
    let first = model.players[0].home_planet;
    let second = worlds[0];
    let target = worlds[1];
    model.map.get_mut(second).colonize(1);
    model.players[0].record_world_acquisition(second);
    let target_position = model.map.get(target).position;
    for (index, origin) in [first, second].into_iter().enumerate() {
        let planet = model.map.get_mut(origin);
        // Keep both origins comfortably inside range; generated coordinates need not make an
        // exact floating-point boundary distance round inward.
        planet.position = target_position + Vec2::X * Planet::SIZE * (index as f32 + 0.5);
        planet.army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    }
    model.players[0].resources = Resources::new(5_000, 5_000, 5_000);
    model.map.get_mut(first).army.insert(Unit::Building(Building::Reactor), Building::MAX_LEVEL);
    model
        .map
        .get_mut(first)
        .army
        .insert(Unit::Building(Building::TidalGenerator), Building::MAX_LEVEL);
    let preview = preview_commands(
        &model,
        1,
        &[TurnCommand::FireOrbitalRailguns {
            target,
        }],
    )
    .unwrap();
    assert_eq!(preview.orbital_strikes[0].origins, vec![first.min(second), first.max(second)]);
    assert_eq!(orbital_railgun_fire_cost(2), Resources::new(0, 0, 2_000));
    assert_eq!(orbital_railgun_fire_energy_cost(2), 10);
    assert_eq!(preview.players[0].resources, Resources::new(5_000, 5_000, 3_000));
    let firing_income = model.players[0]
        .energy_grid(&model.map)
        .with_action_demand(orbital_railgun_fire_energy_cost(2))
        .scale_resources(model.players[0].raw_resource_production(&model.map));
    let submissions = vec![
        TurnSubmission::new(
            1,
            model.turn,
            vec![TurnCommand::FireOrbitalRailguns {
                target,
            }],
        ),
        TurnSubmission::new(2, model.turn, Vec::new()),
    ];

    resolve_turn(&mut model, &submissions).unwrap();
    assert_eq!(model.players[0].resources, Resources::new(5_000, 5_000, 3_000) + firing_income);
    assert_eq!(model.orbital_strikes.len(), 1);
    let strike = &model.orbital_strikes[0];
    assert_eq!(strike.turn, model.turn);
    assert_eq!(strike.origins, vec![first.min(second), first.max(second)]);
    assert_eq!(strike.target, target);
    assert_eq!(
        strike.chance_basis_points,
        orbital_railgun_destruction_basis_points(&model.map, &[first, second], target)
    );
    assert_eq!(model.map.get(target).is_destroyed, strike.destroyed);
    let saved = PersistedGame::new(model).to_json().unwrap();
    assert!(PersistedGame::from_json(saved).is_ok());
}

#[test]
fn orbital_railgun_chance_combines_firing_levels_with_centered_planet_size_modifier() {
    let mut model = started_model(2);
    let first = model.players[0].home_planet;
    let second = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    let target = model.players[1].home_planet;
    model.map.get_mut(first).army.insert(Unit::Building(Building::OrbitalRailgun), 5);
    model.map.get_mut(second).army.insert(Unit::Building(Building::OrbitalRailgun), 2);

    for (diameter, first_chance, combined_chance) in
        [(1_500, 2_700, 3_700), (10_000, 2_450, 3_450), (120_000, 2_300, 3_300)]
    {
        model.map.get_mut(target).diameter = diameter;
        assert_eq!(
            orbital_railgun_destruction_basis_points(&model.map, &[first], target),
            first_chance
        );
        assert_eq!(
            orbital_railgun_destruction_basis_points(&model.map, &[first, second], target),
            combined_chance
        );
    }
}

#[test]
fn planetary_shield_levels_reduce_railgun_chance_twice_as_much_when_overloaded() {
    let mut model = started_model(2);
    let origin = model.players[0].home_planet;
    let target = model.players[1].home_planet;
    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    let target_planet = model.map.get_mut(target);
    target_planet.diameter = 10_000;
    target_planet.army.insert(Unit::Building(Building::PlanetaryShield), 2);

    assert_eq!(orbital_railgun_destruction_basis_points(&model.map, &[origin], target), 250);
    model.map.get_mut(target).shield_overload = ShieldOverloadState::Overloaded;
    assert_eq!(orbital_railgun_destruction_basis_points(&model.map, &[origin], target), 50);

    model
        .map
        .get_mut(target)
        .army
        .insert(Unit::Building(Building::PlanetaryShield), Building::MAX_LEVEL);
    assert_eq!(orbital_railgun_destruction_basis_points(&model.map, &[origin], target), 0);
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(16))]

    #[test]
    /// Round-trips arbitrary compact seeds without changing valid state.
    fn serialized_state_round_trips(seed in proptest::prelude::any::<u64>()) {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&seed.to_le_bytes());
        let model = GameModel::new(bytes, GameRules::default()).unwrap();
        let persisted = PersistedGame::new(model);
        let json = persisted.to_json().unwrap();
        let loaded = PersistedGame::from_json(json).unwrap();
        proptest::prop_assert_eq!(
            serde_json::to_vec(&persisted).unwrap(),
            serde_json::to_vec(&loaded).unwrap()
        );
    }

    #[test]
    /// Arbitrary valid games resolve deterministically and retain ownership/unit invariants.
    fn arbitrary_empty_turns_preserve_invariants(
        seed in proptest::array::uniform32(proptest::prelude::any::<u8>()),
        player_count in 2_u8..=4,
    ) {
        let rules = GameRules {
            player_count,
            ..GameRules::default()
        };
        let mut left = GameModel::new(seed, rules).unwrap();
        left.start().unwrap();
        let mut right = left.clone();
        let submissions = left
            .players
            .iter()
            .map(|player| TurnSubmission::new(player.id, left.turn, Vec::new()))
            .collect::<Vec<_>>();

        let left_result = resolve_turn(&mut left, &submissions).unwrap();
        let right_result = resolve_turn(&mut right, &submissions).unwrap();
        proptest::prop_assert_eq!(left_result, right_result);
        proptest::prop_assert_eq!(
            serde_json::to_vec(&left).unwrap(),
            serde_json::to_vec(&right).unwrap()
        );
        left.validate().unwrap();

        let player_ids = left.players.iter().map(|player| player.id).collect::<HashSet<_>>();
        proptest::prop_assert_eq!(player_ids.len(), usize::from(player_count));
        for planet in &left.map.planets {
            for owner in [planet.owned, planet.controlled].into_iter().flatten() {
                proptest::prop_assert!(player_ids.contains(&owner));
            }
            for count in planet.army.values() {
                proptest::prop_assert!(
                    serde_json::to_value(count).unwrap().as_u64().is_some()
                );
            }
        }
    }
}

#[test]
fn joint_scouts_return_to_their_own_commander_without_duplicate_survivors() {
    let mut model = started_model(3);
    let first = model.players[0].home_planet;
    let second = model.players[1].home_planet;
    let target = model.players[2].home_planet;
    model.map.get_mut(target).army =
        Army::from([(Unit::Defense(Defense::RocketLauncher), 10)]).into();
    model.map.get_mut(first).army.insert(Unit::probe(), 200);
    model.map.get_mut(first).army.insert(Unit::Ship(Ship::LightFighter), 1);
    model.map.get_mut(second).army.insert(Unit::probe(), 200);
    for player in &mut model.players {
        player.resources.deuterium = 1_000_000;
    }
    let command = TurnCommand::SendJointMission {
        attack_id: 901,
        mission_id: 9010,
        destination: target,
        objective: Icon::Attack,
        bombing: BombingRaid::None,
        combat_probes: true,
        contributions: vec![
            JointAttackContribution {
                player_id: 1,
                origin: first,
                army: Army::from([(Unit::probe(), 200), (Unit::Ship(Ship::LightFighter), 1)]),
                bombing: BombingRaid::None,
                combat_probes: true,
                battle_plan: Default::default(),
            },
            JointAttackContribution {
                player_id: 2,
                origin: second,
                army: Army::from([(Unit::probe(), 200)]),
                bombing: BombingRaid::None,
                combat_probes: false,
                battle_plan: Default::default(),
            },
        ],
    };
    let turn = model.turn;
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, turn, vec![command]),
            TurnSubmission::new(2, turn, vec![]),
            TurnSubmission::new(3, turn, vec![]),
        ],
    )
    .unwrap();
    for _ in 0..40 {
        if model.player(1).unwrap().reports.iter().any(|report| {
            report.mission.joint_attack.as_ref().is_some_and(|attack| attack.id == 901)
        }) {
            break;
        }
        empty_turn(&mut model);
    }
    let report = model
        .player(1)
        .unwrap()
        .reports
        .iter()
        .find(|report| report.mission.joint_attack.as_ref().is_some_and(|attack| attack.id == 901))
        .unwrap();
    let attack = report.mission.joint_attack.as_ref().unwrap();
    assert!(!attack.scouts.contains_key(&1));
    let scouts = attack.scouts[&2];
    assert!(scouts > 0);
    assert_eq!(
        model
            .missions
            .iter()
            .filter(|mission| mission.owner == 2)
            .map(|mission| mission.army.amount(&Unit::probe()))
            .sum::<usize>(),
        scouts
    );
    assert!(model
        .missions
        .iter()
        .filter(|mission| mission.owner == 2)
        .all(|mission| mission.destination == second));
    assert_eq!(
        model
            .missions
            .iter()
            .filter(|mission| mission.owner == 1)
            .map(|mission| mission.army.amount(&Unit::probe()))
            .sum::<usize>(),
        attack.survivors.get(&1).map_or(0, |army| army.amount(&Unit::probe()))
    );
}
