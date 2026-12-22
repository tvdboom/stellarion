use super::*;

use crate::core::audio::PlayAudioMsg;
use crate::core::combat::report::{CombatReport, MissionReport};
use crate::core::identity::{GameId, UserId};
use crate::core::map::icon::Icon;
use crate::core::map::planet::PlanetKind;
use crate::core::messages::MessageLevel;
use crate::core::missions::Mission;
use crate::core::player::Player;
use crate::core::resources::Resources;
use crate::core::simulation::{
    resolve_turn, GameModel, GameRules, MatchStatus, OrbitalStrike, TurnCommand, TurnSubmission,
};
use crate::core::turns::start_turn;
use crate::core::units::buildings::Building;
use crate::multiplayer::client::tests::{local_practice_app_with_players, settle_local_practice};
use crate::multiplayer::client::{MultiplayerRequest, PendingTurnCommands};
use crate::multiplayer::model::GameMembership;
use crate::test_support::empty_report;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[test]
fn local_practice_switches_center_home_world_even_on_first_view_of_a_turn() {
    let mut app = local_practice_app_with_players(2);
    app.add_plugins(AssetPlugin::default())
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy_kira_audio::AudioSource>()
        .init_resource::<Settings>()
        .init_resource::<WorldAssets>()
        .init_resource::<UiState>()
        .init_resource::<NextState<GameState>>()
        .add_message::<StartTurnMsg>()
        .add_message::<PublicStructureChangeMsg>()
        .add_message::<PlayAudioMsg>()
        .add_systems(First, start_turn.run_if(resource_exists::<Map>))
        .add_systems(Update, (refresh_gameplay_projection, refresh_turn_draft).chain());
    let camera = app
        .world_mut()
        .spawn((
            MainCamera,
            Transform::from_xyz(125., -375., 7.),
            Projection::Orthographic(OrthographicProjection {
                scale: 0.6,
                ..OrthographicProjection::default_2d()
            }),
        ))
        .id();
    settle_local_practice(&mut app);

    for turn in 1..=2 {
        // The first switch after advancing presents a new turn; repeated switches do not.
        for _ in 0..3 {
            let player_id = if app.world().resource::<Player>().id == 1 {
                2
            } else {
                1
            };
            let old_home = app.world().resource::<Player>().home_planet;
            app.world_mut().insert_resource(UiState {
                planet_selected: Some(old_home),
                to_selected: true,
                ..default()
            });
            app.world_mut().get_mut::<Transform>(camera).unwrap().translation =
                Vec3::new(125., -375., 7.);
            app.world_mut().write_message(MultiplayerRequest::SwitchLocalPracticePlayer(player_id));
            settle_local_practice(&mut app);
            app.update();

            let player = app.world().resource::<Player>();
            assert_eq!(player.id, player_id);
            let home = app.world().resource::<Map>().get(player.home_planet);
            assert_eq!(
                app.world().get::<Transform>(camera).unwrap().translation,
                home.position.extend(7.),
                "player {player_id} must be centered on turn {turn}"
            );
            assert!(app.world().resource::<UiState>().planet_selected.is_none());
            let Projection::Orthographic(projection) =
                app.world().get::<Projection>(camera).unwrap()
            else {
                panic!("the strategic camera must remain orthographic");
            };
            assert_eq!(projection.scale, 0.6);
        }
        if turn == 1 {
            let position = Vec3::new(125., -375., 7.);
            app.world_mut().get_mut::<Transform>(camera).unwrap().translation = position;
            app.world_mut().write_message(MultiplayerRequest::AdvanceLocalPracticeTurn);
            settle_local_practice(&mut app);
            app.update();
            assert_eq!(app.world().resource::<Settings>().turn, 2);
            assert_eq!(
                app.world().get::<Transform>(camera).unwrap().translation,
                position,
                "advancing a turn without switching players must preserve the camera"
            );
        }
    }
}

#[test]
/// The loading lifecycle distinguishes deferred, in-flight, and ready groups.
fn loading_state_has_explicit_transitions() {
    assert_ne!(GameplayAssetState::Deferred, GameplayAssetState::Loading);
    assert_ne!(GameplayAssetState::Loading, GameplayAssetState::Ready);
    assert_ne!(GameplayAssetState::Loading, GameplayAssetState::Failed);
}

#[test]
fn a_new_turn_keeps_its_public_railgun_strike_for_playback() {
    let mut model = GameModel::new([44; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let origin = model.players[0].home_planet;
    let target = model.players[1].home_planet;
    model.orbital_strikes.push(OrbitalStrike {
        turn: model.turn,
        origins: vec![origin],
        target,
        chance_basis_points: 350,
        destroyed: false,
    });

    let mut pending = PendingTurnCommands::default();
    pending.reset(model.turn);
    let preview = gameplay_draft_projection(
        &model,
        model.players[0].id,
        &pending,
        &MultiplayerSession::default(),
    );

    assert!(preview.is_none(), "an empty new-turn draft must not clear a resolved strike");
    assert_eq!(preview.as_ref().unwrap_or(&model).orbital_strikes, model.orbital_strikes);
}

#[test]
fn newly_resolved_railgun_strike_warns_every_player_without_spoiling_the_outcome() {
    let mut model = GameModel::new(
        [45; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let shooter = model.players[0].id;
    let target_player = model.players[1].id;
    let observer = model.players[2].id;
    let origin = model.players[0].home_planet;
    let target = model.players[1].home_planet;
    let previous = model.map.clone();
    model.orbital_strikes.push(OrbitalStrike {
        turn: model.turn,
        origins: vec![origin],
        target,
        chance_basis_points: 500,
        destroyed: false,
    });
    let prior_turn = model.turn.saturating_sub(1);

    for _player in [shooter, target_player, observer] {
        let notifications = orbital_strike_notifications(Some(&previous), &model, prior_turn);
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].level, MessageLevel::Warning);
        assert_eq!(
            notifications[0].message,
            format!(
                "Planet {} is being attacked by an Orbital Railgun.",
                model.map.get(target).name
            )
        );
        assert_eq!(notifications[0].action, Some(MessageAction::FocusRailgunTarget(target)));
    }

    assert!(
        orbital_strike_notifications(Some(&previous), &model, model.turn).is_empty(),
        "refreshing the same canonical turn must not duplicate the warning"
    );
    assert!(orbital_strike_notifications(None, &model, prior_turn).is_empty());
}

#[test]
fn newly_eliminated_player_is_announced_to_the_remaining_opponents_once() {
    let mut model = GameModel::new(
        [47; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let attacker = model.players[0].id;
    let eliminated = model.players[1].id;
    let observer = model.players[2].id;
    let defeated_home = model.players[1].home_planet;
    let previous = model.map.clone();
    let home = model.map.get_mut(defeated_home);
    home.owned = Some(attacker);
    home.controlled = Some(attacker);
    model.players[1].spectator = true;

    let game_id = GameId::new("elimination-notification");
    let members = [(attacker, "Attacker"), (eliminated, "Fallen empire"), (observer, "Observer")]
        .into_iter()
        .map(|(player_id, display_name)| GameMembership {
            game_id: game_id.clone(),
            player_id,
            user_id: UserId::new(format!("user-{player_id}")),
            display_name: display_name.into(),
            is_creator: player_id == attacker,
            identity_version: 1,
            connected: true,
        })
        .collect::<Vec<_>>();
    for local_player in [attacker, observer] {
        let notifications =
            player_elimination_notifications(Some(&previous), &model, &members, local_player);
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].level, MessageLevel::Warning);
        assert_eq!(notifications[0].message, "Fallen empire has been eliminated.");
    }
    assert!(
        player_elimination_notifications(Some(&previous), &model, &members, eliminated).is_empty(),
        "the defeated player receives the end-game presentation instead"
    );
    assert!(
        player_elimination_notifications(Some(&model.map), &model, &members, observer).is_empty(),
        "refreshing the same snapshot must not repeat the notification"
    );
    assert!(player_elimination_notifications(None, &model, &members, observer).is_empty());

    model.rules.player_count = 2;
    assert!(
        player_elimination_notifications(Some(&previous), &model, &members, observer).is_empty(),
        "two-player games end instead of continuing after an elimination"
    );
    model.rules.player_count = 3;
    model.status = MatchStatus::Finished;
    assert!(
        player_elimination_notifications(Some(&previous), &model, &members, observer).is_empty(),
        "terminal resolution is already communicated by the end-game presentation"
    );
}

#[test]
fn successful_railgun_destruction_keeps_its_outcome_out_of_the_public_toast() {
    let mut model = GameModel::new([46; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let origin = model.players[0].home_planet;
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| planet.is_moon())
        .map(|planet| planet.id)
        .expect("the generated map should contain a moon");
    let previous = model.map.clone();
    model.map.get_mut(target).is_destroyed = true;
    model.orbital_strikes.push(OrbitalStrike {
        turn: model.turn,
        origins: vec![origin],
        target,
        chance_basis_points: 500,
        destroyed: true,
    });

    let railgun_notifications =
        orbital_strike_notifications(Some(&previous), &model, model.turn.saturating_sub(1));
    assert_eq!(railgun_notifications.len(), 1);
    assert_eq!(
        railgun_notifications[0].message,
        format!("Moon {} is being attacked by an Orbital Railgun.", model.map.get(target).name)
    );
    assert_eq!(railgun_notifications[0].action, Some(MessageAction::FocusRailgunTarget(target)));
    let destroyed = newly_destroyed_planets(Some(&previous), &model, model.turn.saturating_sub(1));
    let combat_destructions = combat_planet_destructions(&model, &destroyed);
    assert!(
        combat_destructions.is_empty(),
        "the public Railgun impact already supplies the explosion"
    );
    assert!(planet_destruction_notifications(&model, &combat_destructions).is_empty());
}

#[test]
fn combat_destruction_is_a_public_focusable_event_for_every_player() {
    let mut model = GameModel::new(
        [48; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let target = model.players[1].home_planet;
    let previous = model.map.clone();
    model.map.get_mut(target).destroy();
    let prior_turn = model.turn.saturating_sub(1);

    let destroyed = newly_destroyed_planets(Some(&previous), &model, prior_turn);
    assert_eq!(destroyed, vec![target]);
    assert_eq!(combat_planet_destructions(&model, &destroyed), vec![target]);
    for _local_player in &model.players {
        let notifications = planet_destruction_notifications(
            &model,
            &combat_planet_destructions(&model, &destroyed),
        );
        assert_eq!(notifications.len(), 1);
        assert_eq!(
            notifications[0].message,
            format!("Planet {} has been destroyed.", model.map.get(target).name)
        );
        assert_eq!(notifications[0].level, MessageLevel::Warning);
        assert_eq!(notifications[0].action, Some(MessageAction::FocusDestroyedPlanet(target)));
    }

    assert!(newly_destroyed_planets(Some(&model.map), &model, prior_turn).is_empty());
    assert!(newly_destroyed_planets(Some(&previous), &model, model.turn).is_empty());
    assert!(newly_destroyed_planets(None, &model, prior_turn).is_empty());
}

#[test]
fn newly_completed_enemy_strategic_structures_create_focusable_notifications_once() {
    let mut model = GameModel::new(
        [31; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let local_player_id = model.players[0].id;
    let enemy_planet = model.players[1].home_planet;
    let previous = model.map.clone();

    model.map.get_mut(enemy_planet).army.insert(Unit::space_dock(), 1);
    model.map.get_mut(enemy_planet).army.insert(Unit::Building(Building::OrbitalRailgun), 1);

    let notifications = public_structure_notifications(Some(&previous), &model, local_player_id);
    assert_eq!(notifications.len(), 2);
    assert!(notifications.iter().all(|(change, _)| {
        change.planet == enemy_planet
            && change.change == PublicStructureChange::Built
            && change.owner == model.players[1].id
    }));
    assert_eq!(
        notifications[0].1.message,
        format!("A Space Dock has been built on planet {}.", model.map.get(enemy_planet).name)
    );
    assert_eq!(
        notifications[0].1.action,
        Some(MessageAction::FocusStructure(enemy_planet, PublicStructure::SpaceDock)),
    );
    assert_eq!(
        notifications[1].1.message,
        format!(
            "An Orbital Railgun has been built on planet {}.",
            model.map.get(enemy_planet).name
        )
    );
    assert_eq!(
        notifications[1].1.action,
        Some(MessageAction::FocusStructure(enemy_planet, PublicStructure::OrbitalRailgun)),
    );

    assert!(public_structure_notifications(Some(&model.map), &model, local_player_id).is_empty());
    assert!(public_structure_notifications(None, &model, local_player_id).is_empty());
    assert!(public_structure_notifications(Some(&previous), &model, model.players[1].id).is_empty());
}

#[test]
fn terraforming_start_is_public_and_completion_is_focusable_for_its_owner() {
    let mut model = GameModel::new(
        [88; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let home = model.players[0].home_planet;
    model.players[0].resources = Resources::new(10_000, 10_000, 10_000);
    let world = model.map.get_mut(home);
    world.army.insert(Unit::Building(Building::Terraformer), 4);
    let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != world.kind).unwrap();
    let prior = model.map.clone();
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(
                1,
                1,
                vec![TurnCommand::StartTerraforming {
                    planet_id: home,
                    target,
                }],
            ),
            TurnSubmission::new(2, 1, vec![]),
            TurnSubmission::new(3, 1, vec![]),
        ],
    )
    .unwrap();
    for enemy in [2, 3] {
        let notices = terraforming_notifications(Some(&prior), &model, enemy);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].action, Some(MessageAction::FocusPlanet(home)));
        assert_eq!(
            notices[0].message,
            format!("Planet {} is being terraformed.", model.map.get(home).name)
        );
    }
    assert!(terraforming_notifications(Some(&prior), &model, 1).is_empty());
    let prior = model.map.clone();
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, 2, vec![]),
            TurnSubmission::new(2, 2, vec![]),
            TurnSubmission::new(3, 2, vec![]),
        ],
    )
    .unwrap();
    assert!(model.map.get(home).terraforming.is_some());
    for viewer in [1, 2, 3] {
        assert!(terraforming_notifications(Some(&prior), &model, viewer).is_empty());
    }
    let prior = model.map.clone();
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(1, 3, vec![]),
            TurnSubmission::new(2, 3, vec![]),
            TurnSubmission::new(3, 3, vec![]),
        ],
    )
    .unwrap();
    let notices = terraforming_notifications(Some(&prior), &model, 1);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].action, Some(MessageAction::FocusTerraformedPlanet(home)));
    assert!(notices[0].message.contains("has been terraformed"));
    assert!(terraforming_notifications(Some(&prior), &model, 2).is_empty());
    assert_eq!(terraforming_notifications(None, &model, 1).len(), 1);
}

#[test]
fn fastest_terraforming_announces_its_start_then_owner_completion_even_after_resume() {
    let mut model = GameModel::new([89; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let home = model.players[0].home_planet;
    model.players[0].resources = Resources::new(10_000, 10_000, 10_000);
    let world = model.map.get_mut(home);
    world.army.insert(Unit::Building(Building::Terraformer), 5);
    let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != world.kind).unwrap();
    let previous = model.map.clone();
    resolve_turn(
        &mut model,
        &[
            TurnSubmission::new(
                1,
                1,
                vec![TurnCommand::StartTerraforming {
                    planet_id: home,
                    target,
                }],
            ),
            TurnSubmission::new(2, 1, vec![]),
        ],
    )
    .unwrap();
    assert!(model.map.get(home).terraforming.is_some());
    for prior in [Some(&previous), None] {
        assert!(terraforming_notifications(prior, &model, 1).is_empty());
        let notices = terraforming_notifications(prior, &model, 2);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].action, Some(MessageAction::FocusPlanet(home)));
        assert!(notices[0].message.contains("is being terraformed"));
    }
    let previous = model.map.clone();
    resolve_turn(
        &mut model,
        &[TurnSubmission::new(1, 2, vec![]), TurnSubmission::new(2, 2, vec![])],
    )
    .unwrap();
    assert!(model.map.get(home).terraforming.is_none());
    for prior in [Some(&previous), None] {
        assert!(terraforming_notifications(prior, &model, 2).is_empty());
        let notices = terraforming_notifications(prior, &model, 1);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].action, Some(MessageAction::FocusTerraformedPlanet(home)));
        assert!(notices[0].message.contains("has been terraformed"));
    }
}

#[test]
fn battle_destruction_notifies_only_nonparticipants_for_each_public_structure() {
    let mut model = GameModel::new(
        [32; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let attacker = model.players[0].id;
    let defender = model.players[1].id;
    let observer = model.players[2].id;
    let target = model.players[1].home_planet;
    model.map.get_mut(target).army.insert(Unit::space_dock(), 1);
    model.map.get_mut(target).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    let previous = model.map.clone();
    model.map.get_mut(target).army.remove(&Unit::space_dock());
    model.map.get_mut(target).army.remove(&Unit::Building(Building::OrbitalRailgun));

    let report = MissionReport {
        id: 91,
        turn: usize::try_from(model.turn).unwrap(),
        surviving_defender: model.map.get(target).army.clone(),
        destination_owned: model.map.get(target).owned,
        destination_controlled: model.map.get(target).controlled,
        combat_report: Some(CombatReport::default()),
        ..empty_report(
            Mission {
                owner: attacker,
                destination: target,
                objective: Icon::Attack,
                ..default()
            },
            previous.get(target).clone(),
        )
    };
    model.player_mut(attacker).unwrap().push_report(report.clone());
    model.player_mut(defender).unwrap().push_report(report);

    let notifications = public_structure_notifications(Some(&previous), &model, observer);
    assert_eq!(notifications.len(), 2);
    assert!(notifications
        .iter()
        .all(|(change, notification)| change.change == PublicStructureChange::Destroyed
            && notification.action == Some(MessageAction::FocusPlanet(target))));
    assert_eq!(
        notifications[0].1.message,
        format!("A Space Dock has been destroyed on planet {}.", model.map.get(target).name)
    );
    assert_eq!(
        notifications[1].1.message,
        format!("An Orbital Railgun has been destroyed on planet {}.", model.map.get(target).name)
    );
    assert!(public_structure_notifications(Some(&previous), &model, attacker).is_empty());
    assert!(public_structure_notifications(Some(&previous), &model, defender).is_empty());

    for player in &mut model.players {
        player.reports.clear();
    }
    assert!(
        public_structure_notifications(Some(&previous), &model, observer).is_empty(),
        "a structure disappearing outside combat is not mislabeled as battle destruction"
    );
}
