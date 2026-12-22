//! Generates current Rust snapshots for disposable SQL contract tests.

use rand::SeedableRng;
use stellarion::core::combat::plan::{BattlePlan, CombatTactic, ProtectionPosture, TargetPriority};
use stellarion::core::combat::resolution::resolve_combat_with_rng;
use stellarion::core::expeditions::valid_expedition_target;
use stellarion::core::map::icon::Icon;
use stellarion::core::map::planet::{Planet, PlanetKind};
use stellarion::core::missions::{BombingRaid, Mission};
use stellarion::core::patrols::{valid_patrol_target, PatrolPhase};
use stellarion::core::resources::Resources;
use stellarion::core::sabotage::SabotageTarget;
use stellarion::core::simulation::{
    preview_commands, resolve_turn, GameModel, GameRules, PersistedGame, TurnCommand,
    TurnSubmission,
};
use stellarion::core::trading::{trading_post_capacity, trading_posts_are_adjacent};
use stellarion::core::units::{buildings::Building, ships::Ship, Amount, Army, Unit};
use stellarion::multiplayer::model::GamePreferences;

fn trade_route_fixtures(model: &GameModel) -> Vec<serde_json::Value> {
    let mut map = model.map.clone();
    let first = &model.players[0];
    let second = &model.players[1];
    map.get_mut(first.home_planet).position = bevy::math::Vec2::ZERO;
    let mut routes = Vec::new();
    for first_level in 0..=Building::MAX_LEVEL + 1 {
        for second_level in 0..=Building::MAX_LEVEL + 1 {
            for distance in [
                0.0, 150.0, 150.01, 300.0, 300.01, 400.0, 450.0, 450.01, 600.0, 600.01, 750.0,
                750.01,
            ] {
                map.get_mut(first.home_planet)
                    .army
                    .insert(Unit::Building(Building::TradingPost), first_level);
                let other = map.get_mut(second.home_planet);
                other.army.insert(Unit::Building(Building::TradingPost), second_level);
                other.position = bevy::math::Vec2::X * distance;
                routes.push(serde_json::json!({
                    "first": map.get(first.home_planet),
                    "second": map.get(second.home_planet),
                    "first_capacity": trading_post_capacity(map.get(first.home_planet), first.id),
                    "second_capacity": trading_post_capacity(map.get(second.home_planet), second.id),
                    "valid": trading_posts_are_adjacent(
                        &map, first.id, first.home_planet, second.id, second.home_planet,
                    ),
                }));
            }
        }
    }
    routes
}

/// Exercises normal multiplayer orders and combat across serialized turn boundaries.
fn combat_fixture(mut model: GameModel) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    assert!(!model.rules.practice_mode);
    let origin = model.players[0].home_planet;
    let destination = model.players[1].home_planet;
    model.map.get_mut(origin).position = bevy::math::Vec2::ZERO;
    model.map.get_mut(destination).position = bevy::math::Vec2::X * Planet::SIZE * 8.0;
    let army = Army::from([
        (Unit::Ship(Ship::LightFighter), 12),
        (Unit::Ship(Ship::Destroyer), 2),
        (Unit::Ship(Ship::Bomber), 2),
    ]);
    for player in &mut model.players {
        player.resources = Resources::new(100_000, 100_000, 100_000);
        for (unit, count) in &army {
            model.map.get_mut(player.home_planet).army.insert(*unit, *count * 2);
        }
    }
    model.validate()?;
    let initial = PersistedGame::new(model.clone());
    let departure = BattlePlan {
        automatic_tactic: false,
        tactic: CombatTactic::Swarm,
        target_priority: TargetPriority::LightTargets,
        protection: ProtectionPosture::Vanguard,
    };
    let revised = BattlePlan {
        tactic: CombatTactic::Interception,
        target_priority: TargetPriority::HeavyTargets,
        protection: ProtectionPosture::Bulwark,
        ..departure
    };
    let defender = BattlePlan {
        tactic: CombatTactic::Bastion,
        target_priority: TargetPriority::MediumTargets,
        protection: ProtectionPosture::BattleLine,
        ..departure
    };
    let mut turns = Vec::new();
    let mut battle_seen = false;
    for index in 0..16 {
        let commands = match index {
            0 => vec![
                TurnCommand::SetBattlePlan {
                    planet_id: origin,
                    battle_plan: BattlePlan {
                        target_priority: TargetPriority::MediumTargets,
                        protection: ProtectionPosture::Vanguard,
                        ..BattlePlan::default()
                    },
                },
                TurnCommand::SendMission {
                    mission_id: 9901,
                    origin,
                    destination,
                    objective: Icon::Attack,
                    army: army.clone(),
                    bombing: BombingRaid::Economic,
                    combat_probes: false,
                    battle_plan: departure,
                    deep_cover: false,
                    jump_gate: false,
                },
            ],
            1 => {
                assert!(model.missions.iter().any(|mission| mission.id == 9901));
                vec![TurnCommand::SetMissionBattlePlan {
                    mission_id: 9901,
                    battle_plan: revised,
                }]
            },
            _ => Vec::new(),
        };
        let submissions = vec![
            TurnSubmission::new(1, model.turn, commands),
            TurnSubmission::new(
                2,
                model.turn,
                if index == 0 {
                    vec![TurnCommand::SetBattlePlan {
                        planet_id: destination,
                        battle_plan: defender,
                    }]
                } else {
                    Vec::new()
                },
            ),
        ];
        // A resumed client must produce exactly the same combat and RNG progression.
        let mut restored: GameModel = serde_json::from_value(serde_json::to_value(&model)?)?;
        restored.validate()?;
        resolve_turn(&mut restored, &submissions)?;
        resolve_turn(&mut model, &submissions)?;
        assert_eq!(serde_json::to_value(&model)?, serde_json::to_value(restored)?);
        turns.push(serde_json::json!({
            "submissions": submissions,
            "resolved": PersistedGame::new(model.clone()),
        }));
        if battle_seen {
            break;
        }
        if let Some(report) = model.players[0].reports.iter().find(|r| r.combat_report.is_some()) {
            assert_eq!(report.mission.battle_plan, revised);
            assert_eq!(report.planet.battle_plan, defender);
            let rounds = &report.combat_report.as_ref().unwrap().rounds;
            assert!(!rounds.is_empty());
            assert!(rounds.iter().flat_map(|r| &r.attacker).all(|u| u.battle_plan == revised));
            assert!(rounds.iter().flat_map(|r| &r.defender).all(|u| u.battle_plan == defender));
            battle_seen = true;
        }
    }
    assert!(battle_seen, "normal multiplayer fixture must resolve a battle");
    Ok(serde_json::json!({ "initial": initial, "turns": turns }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let battle_plans = CombatTactic::ALL
        .into_iter()
        .flat_map(|tactic| {
            TargetPriority::ALL.into_iter().flat_map(move |target_priority| {
                ProtectionPosture::ALL.into_iter().map(move |protection| BattlePlan {
                    automatic_tactic: false,
                    tactic,
                    target_priority,
                    protection,
                })
            })
        })
        .flat_map(|plan| {
            [
                plan,
                BattlePlan {
                    automatic_tactic: true,
                    ..plan
                },
            ]
        })
        .collect::<Vec<_>>();
    let rules = GameRules {
        planets_per_player: 5,
        moons_percent: 0,
        space_fauna_percent: 15,
        independent_populations: false,
        colonizable_percent: 50,
        player_count: 4,
        practice_mode: false,
    };
    let lobby = PersistedGame::new(GameModel::new([7; 32], rules.clone())?);
    let mut active = GameModel::new(
        [8; 32],
        GameRules {
            player_count: 2,
            ..rules
        },
    )?;
    active.start()?;
    let battle_mission = Mission::new_with_id(
        7,
        1,
        1,
        active.map.get(active.players[0].home_planet),
        active.map.get(active.players[1].home_planet),
        Icon::Attack,
        Army::from([(Unit::Ship(Ship::LightFighter), 3)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    let battle_report = resolve_combat_with_rng(
        1,
        &battle_mission,
        active.map.get(active.players[1].home_planet),
        &mut rand_chacha::ChaCha8Rng::seed_from_u64(7),
    );
    let mut active_three = GameModel::new(
        [9; 32],
        GameRules {
            player_count: 3,
            ..rules.clone()
        },
    )?;
    active_three.start()?;
    let mut resolved = active.clone();
    resolve_turn(
        &mut resolved,
        &[TurnSubmission::new(1, 1, vec![]), TurnSubmission::new(2, 1, vec![])],
    )?;
    println!(
        "{}",
        serde_json::json!({
            "game_preferences": GamePreferences::default(),
            "battle_plan": BattlePlan::default(),
            "battle_plans": battle_plans,
            "battle_report": battle_report,
            "combat_game": combat_fixture(active.clone())?,
            "patrol_game": patrol_fixture(active.clone())?,
            "expedition_game": expedition_fixture(active.clone())?,
            "sabotage_game": sabotage_fixture(active.clone())?,
            "terraforming_game": terraforming_fixture(active.clone())?,
            "intercept_game": intercept_fixture(active.clone())?,
            "patrol_contacts": patrol_contact_fixture(active.clone())?,
            "trade_routes": trade_route_fixtures(&active),
            "lobby": lobby,
            "active": PersistedGame::new(active),
            "active_three": PersistedGame::new(active_three),
            "resolved": PersistedGame::new(resolved),
        })
    );
    Ok(())
}

fn terraforming_fixture(
    mut model: GameModel,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let home = model.players[0].home_planet;
    model.players[0].resources = Resources::new(10_000, 10_000, 10_000);
    let planet = model.map.get_mut(home);
    planet.army.insert(Unit::Building(Building::Terraformer), 4);
    let target = PlanetKind::PLANETS.into_iter().find(|target| *target != planet.kind).unwrap();
    let command = TurnCommand::StartTerraforming {
        planet_id: home,
        target,
    };
    let submission = TurnSubmission::new(1, model.turn, vec![command]);
    let mut quick = model.clone();
    quick.map.get_mut(home).army.insert(Unit::Building(Building::Terraformer), 5);
    resolve_turn(&mut quick, &[submission.clone(), TurnSubmission::new(2, 1, vec![])])?;
    resolve_turn(
        &mut quick,
        &[TurnSubmission::new(1, 2, vec![]), TurnSubmission::new(2, 2, vec![])],
    )?;
    resolve_turn(&mut model, &[submission.clone(), TurnSubmission::new(2, 1, vec![])])?;
    let started = PersistedGame::new(model.clone());
    for turn in 2..=3 {
        resolve_turn(
            &mut model,
            &[TurnSubmission::new(1, turn, vec![]), TurnSubmission::new(2, turn, vec![])],
        )?;
    }
    Ok(
        serde_json::json!({"home": home, "submission": submission, "started": started, "completed": PersistedGame::new(model), "fast_completed": PersistedGame::new(quick)}),
    )
}

/// Exercises final-approach interception, a surviving target's same-turn arrival and return.
fn intercept_fixture(
    mut model: GameModel,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use bevy::prelude::{Rect, Vec2};
    model.rules.space_fauna_percent = 0;
    model.rules.independent_populations = false;
    model.map.rect = Rect::from_corners(Vec2::splat(-10_000.0), Vec2::splat(10_000.0));
    let home = model.players[0].home_planet;
    let enemy_home = model.players[1].home_planet;
    model.map.get_mut(home).position = Vec2::ZERO;
    model.map.get_mut(enemy_home).position = Vec2::X * Planet::SIZE * 30.0;
    model.map.get_mut(home).army.insert(Unit::Ship(Ship::LightFighter), 100);
    let moon_id = model.map.planets.iter().map(|planet| planet.id).max().unwrap_or(0) + 1;
    let mut moon = Planet::new_with_rng(
        moon_id,
        "Intercept Radar".to_owned(),
        Vec2::ZERO,
        true,
        1.0,
        &mut rand_chacha::ChaCha8Rng::from_seed([54; 32]),
    );
    moon.controlled = Some(1);
    moon.army.insert(Unit::Building(Building::OrbitalRadar), 30);
    model.map.planets.push(moon);
    for player in &mut model.players {
        player.resources = Resources::new(100_000, 100_000, 100_000);
    }
    model.missions.push(Mission::new_with_id(
        9903,
        model.turn as usize,
        2,
        model.map.get(enemy_home),
        model.map.get(home),
        Icon::Spy,
        Army::from([(Unit::probe(), 100)]),
        BombingRaid::None,
        false,
        false,
        None,
    ));
    // This deterministic matchup leaves Probe survivors after space combat. They must
    // still reach the planet during the same turn, despite already spending their movement.
    model.missions.last_mut().ok_or("missing interception target")?.position =
        Vec2::X * Planet::SIZE * 3.0;
    model.validate()?;
    let initial = PersistedGame::new(model.clone());
    let launch = TurnCommand::SendIntercept {
        mission_id: 9904,
        origin: home,
        target: 9903,
        army: Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
        battle_plan: BattlePlan::default(),
    };
    let draft = PersistedGame::new(preview_commands(&model, 1, std::slice::from_ref(&launch))?);
    let mut turns = Vec::new();
    for step in 0..30 {
        let submissions = vec![
            TurnSubmission::new(
                1,
                model.turn,
                if step == 0 {
                    vec![launch.clone()]
                } else {
                    vec![]
                },
            ),
            TurnSubmission::new(2, model.turn, vec![]),
        ];
        resolve_turn(&mut model, &submissions)?;
        turns.push(serde_json::json!({ "submissions": submissions, "resolved": PersistedGame::new(model.clone()) }));
        if model.missions.is_empty() {
            break;
        }
    }
    assert!(model.missions.is_empty());
    assert!(model.players[1]
        .reports
        .iter()
        .any(|report| report.mission.objective == Icon::Intercept
            && report.surviving_defender.has_army()));
    assert!(model.players[1].reports.iter().any(|report| {
        report.mission.objective == Icon::Spy && report.turn == initial.state.turn as usize + 1
    }));
    Ok(serde_json::json!({ "initial": initial, "draft": draft, "launch": launch, "turns": turns }))
}

/// Exercises dispatch, a complete operating duration, upkeep, return and recovery snapshots.
fn patrol_fixture(mut model: GameModel) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    model.rules.space_fauna_percent = 0;
    let origin = model.players[0].home_planet;
    let point = (1..20)
        .flat_map(|x| (1..20).map(move |y| (x, y)))
        .map(|(x, y)| {
            model.map.rect.min
                + model.map.rect.size() * bevy::math::Vec2::new(x as f32 / 20.0, y as f32 / 20.0)
        })
        .filter(|point| valid_patrol_target(&model.map, origin, *point, Some(2)))
        .max_by(|a, b| {
            a.distance_squared(model.map.get(origin).position)
                .total_cmp(&b.distance_squared(model.map.get(origin).position))
        })
        .ok_or("no patrol center in fixture map")?;
    let army = Army::from([(Unit::Ship(Ship::Cruiser), 3)]);
    model.map.get_mut(origin).army.extend(army.clone());
    model.players[0].resources.deuterium = 100_000;
    model.validate()?;
    let initial = PersistedGame::new(model.clone());
    let launch = TurnCommand::SendPatrol {
        mission_id: 9902,
        origin,
        center: point,
        army,
        turns: Some(2),
    };
    let mut turns = Vec::new();
    for index in 0..50 {
        let submissions = vec![
            TurnSubmission::new(
                1,
                model.turn,
                if index == 0 {
                    vec![
                        launch.clone(),
                        TurnCommand::SetPatrolFriendly {
                            mission_id: 9902,
                            player_id: 2,
                            friendly: true,
                        },
                    ]
                } else {
                    vec![]
                },
            ),
            TurnSubmission::new(2, model.turn, vec![]),
        ];
        resolve_turn(&mut model, &submissions)?;
        turns.push(serde_json::json!({ "submissions": submissions, "resolved": PersistedGame::new(model.clone()) }));
        if model.missions.is_empty() {
            break;
        }
    }
    assert!(model.missions.is_empty(), "patrol fixture must return and dock");
    Ok(serde_json::json!({ "initial": initial, "turns": turns, "launch": launch }))
}

/// Friendly observations use the normal persisted report envelope, without combat rounds.
fn patrol_contact_fixture(
    mut model: GameModel,
) -> Result<PersistedGame, Box<dyn std::error::Error>> {
    model.rules.space_fauna_percent = 0;
    let point = (1..20)
        .flat_map(|x| (1..20).map(move |y| (x, y)))
        .map(|(x, y)| {
            model.map.rect.min
                + model.map.rect.size() * bevy::math::Vec2::new(x as f32 / 20.0, y as f32 / 20.0)
        })
        .find(|point| valid_patrol_target(&model.map, model.players[0].home_planet, *point, None))
        .ok_or("no friendly patrol center")?;
    for owner in [1, 2] {
        model.player_mut(owner)?.resources.deuterium = 100_000;
        let mut mission = Mission::new_patrol(
            9910 + owner,
            model.turn as usize,
            owner,
            model.map.get(model.player(owner)?.home_planet),
            point,
            Army::from([(Unit::Ship(Ship::Cruiser), 10)]),
            None,
        );
        mission.position = point;
        mission.travel_turns = 1;
        let patrol = mission.patrol.as_mut().ok_or("missing patrol")?;
        patrol.phase = PatrolPhase::OnStation;
        patrol.friendly_players.insert(3 - owner);
        model.missions.push(mission);
    }
    for _ in 0..8 {
        let turn = model.turn;
        resolve_turn(
            &mut model,
            &[TurnSubmission::new(1, turn, vec![]), TurnSubmission::new(2, turn, vec![])],
        )?;
        if model
            .players
            .iter()
            .all(|player| player.reports.iter().any(|report| report.is_patrol_contact()))
        {
            model.validate()?;
            return Ok(PersistedGame::new(model));
        }
    }
    Err("friendly patrol fixture did not detect its contacts".into())
}

/// Exercises discovery cargo and both travel legs through the current snapshot transport.
fn expedition_fixture(
    mut model: GameModel,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    model.rules.space_fauna_percent = 0;
    model.rules.independent_populations = false;
    let origin = model.players[0].home_planet;
    let center = (1..20)
        .flat_map(|x| (1..20).map(move |y| (x, y)))
        .map(|(x, y)| {
            model.map.rect.min
                + model.map.rect.size() * bevy::math::Vec2::new(x as f32 / 20.0, y as f32 / 20.0)
        })
        .find(|point| valid_expedition_target(&model.map, origin, *point))
        .ok_or("no expedition destination")?;
    let army = Army::from([(Unit::colony_ship(), 2), (Unit::Ship(Ship::Cruiser), 3)]);
    model.map.get_mut(origin).army.extend(army.clone());
    model.players[0].resources.deuterium = 100_000;
    model.validate()?;
    let initial = PersistedGame::new(model.clone());
    let launch = TurnCommand::SendExpedition {
        mission_id: 9903,
        origin,
        center,
        army,
        battle_plan: BattlePlan::default(),
    };
    let mut turns = Vec::new();
    for index in 0..100 {
        let submissions = vec![
            TurnSubmission::new(
                1,
                model.turn,
                if index == 0 {
                    vec![launch.clone()]
                } else {
                    vec![]
                },
            ),
            TurnSubmission::new(2, model.turn, vec![]),
        ];
        resolve_turn(&mut model, &submissions)?;
        turns.push(serde_json::json!({ "submissions": submissions, "resolved": PersistedGame::new(model.clone()) }));
        if model.missions.is_empty() {
            break;
        }
    }
    assert!(model.missions.is_empty(), "expedition must return and dock");
    Ok(serde_json::json!({ "initial": initial, "turns": turns, "launch": launch }))
}

/// Three separately targeted probe operations disable orbitals for one planning turn.
fn sabotage_fixture(mut model: GameModel) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    model.rules.space_fauna_percent = 0;
    model.rules.independent_populations = false;
    let origin = model.players[0].home_planet;
    let target = model.players[1].home_planet;
    model.players[0].resources.deuterium = 100_000;
    model.map.get_mut(origin).army.insert(Unit::probe(), 25);
    model.map.get_mut(target).army.clear();
    for target_type in SabotageTarget::ALL {
        model.map.get_mut(target).army.insert(Unit::Building(target_type.building()), 1);
    }
    let scan = Mission::new_with_id(
        9800,
        1,
        1,
        model.map.get(origin),
        model.map.get(target),
        Icon::Spy,
        Army::from([(Unit::probe(), 25)]),
        BombingRaid::None,
        false,
        false,
        None,
    );
    let report = resolve_combat_with_rng(
        1,
        &scan,
        model.map.get(target),
        &mut rand_chacha::ChaCha8Rng::seed_from_u64(19),
    );
    model.players[0].push_report(report);
    model.validate()?;
    let initial = PersistedGame::new(model.clone());
    let commands = SabotageTarget::ALL
        .into_iter()
        .enumerate()
        .map(|(index, target_type)| TurnCommand::SendSabotage {
            mission_id: 9904 + index as u64,
            origin,
            destination: target,
            target: target_type,
            army: Army::from([(Unit::probe(), 5)]),
            deep_cover: false,
            battle_plan: BattlePlan::default(),
        })
        .collect::<Vec<_>>();
    let mut turns = Vec::new();
    for index in 0..100 {
        let submissions = vec![
            TurnSubmission::new(
                1,
                model.turn,
                if index == 0 {
                    commands.clone()
                } else {
                    vec![]
                },
            ),
            TurnSubmission::new(2, model.turn, vec![]),
        ];
        resolve_turn(&mut model, &submissions)?;
        turns.push(serde_json::json!({"submissions":submissions,"resolved":PersistedGame::new(model.clone())}));
        if model.missions.is_empty() {
            break;
        }
    }
    assert!(model.missions.is_empty(), "sabotage probes must return and dock");
    assert_eq!(
        turns
            .iter()
            .filter(|turn| turn["resolved"]["state"]["map"]["planets"][target]["sabotage"]
                ["jump_gate"]
                == true)
            .count(),
        1
    );
    Ok(serde_json::json!({"initial":initial,"turns":turns,"commands":commands,"target":target}))
}
