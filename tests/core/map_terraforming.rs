use super::*;

use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::ecs::system::RunSystemOnce;
use bevy_kira_audio::AudioSource;

use crate::core::identity::{GameCode, GameId};
use crate::core::resources::Resources;
use crate::core::simulation::{
    preview_commands, resolve_turn, GameModel, GameRules, PersistedGame, TurnCommand,
    TurnSubmission,
};
use crate::core::units::{buildings::Building, Unit};
use crate::multiplayer::model::GameRecord;

fn publish(world: &mut World, model: &GameModel, viewer: PlayerId) {
    world.insert_resource(model.map.clone());
    world.insert_resource(model.player(viewer).unwrap().clone());
    world.resource_mut::<MultiplayerSession>().active_game = Some(GameRecord {
        id: GameId::new("terraforming"),
        code: GameCode::new("ABCDEF"),
        revision: model.turn,
        saved_at: 0,
        max_players: 2,
        status: model.status,
        persisted: PersistedGame::new(model.clone()),
        members: vec![],
        submitted_players: vec![],
    });
}

fn advance(world: &mut World, seconds: f32) {
    world.resource_mut::<Time>().advance_by(Duration::from_secs_f32(seconds));
    world.run_system_once(animate_terraforming).unwrap();
}

#[test]
fn public_atmospheric_effects_follow_canonical_projects_and_reveal_art_once() {
    let mut model = GameModel::new([41; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let home = model.players[0].home_planet;
    model.players[0].resources = Resources::new(10_000, 10_000, 10_000);
    let planet = model.map.get_mut(home);
    planet.army.insert(Unit::Building(Building::Terraformer), 4);
    let before_kind = planet.kind;
    let old_name = planet.image();
    let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != before_kind).unwrap();

    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>();
    let world = app.world_mut();
    world.init_resource::<WorldAssets>();
    world.init_resource::<Time>();
    world.init_resource::<Playback>();
    world.init_resource::<TerraformingAppearance>();
    world.init_resource::<MultiplayerSession>();
    world.init_resource::<UiState>();
    world.init_resource::<Textures>();
    let original = world.resource_mut::<Assets<Image>>().add(Image::default());
    world.resource_mut::<WorldAssets>().images.insert(old_name, original.clone());
    let sprite = world
        .spawn((
            PlanetCmp::new(home),
            Sprite {
                image: original.clone(),
                ..default()
            },
        ))
        .id();
    publish(world, &model, 2);
    advance(world, 0.1);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), 0);

    // The ordering player sees the local effect before submission. Other viewers still see
    // the canonical state until their turn advances.
    publish(world, &model, 1);
    let draft = preview_commands(
        &model,
        1,
        &[TurnCommand::StartTerraforming {
            planet_id: home,
            target,
        }],
    )
    .unwrap();
    world.insert_resource(draft.map);
    advance(world, 0.1);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), Layer::ALL.len());
    publish(world, &model, 2);
    advance(world, 0.1);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), 0);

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
    publish(world, &model, 2);
    advance(world, 0.1);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), Layer::ALL.len());
    let strengths = world
        .query::<&TerraformingSoundSource>()
        .iter(world)
        .map(|source| source.strength)
        .collect::<Vec<_>>();
    assert_eq!(strengths, [1.0]);
    assert!(world
        .query::<(&TerraformingEffect, &Pickable)>()
        .iter(world)
        .all(|(effect, pickable)| effect.planet == home && *pickable == Pickable::IGNORE));
    let active_cloud = world
        .query::<(&TerraformingEffect, &Sprite)>()
        .iter(world)
        .find(|(effect, _)| effect.layer == Layer::Clouds(0))
        .unwrap()
        .1
        .rect;
    advance(world, 2.0);
    let moved_cloud = world
        .query::<(&TerraformingEffect, &Sprite)>()
        .iter(world)
        .find(|(effect, _)| effect.layer == Layer::Clouds(0))
        .unwrap()
        .1
        .rect;
    assert_ne!(active_cloud, moved_cloud);

    resolve_turn(
        &mut model,
        &[TurnSubmission::new(1, 2, vec![]), TurnSubmission::new(2, 2, vec![])],
    )
    .unwrap();
    assert!(model.map.get(home).terraforming.is_some());
    let active_projection = model.map.clone();
    resolve_turn(
        &mut model,
        &[TurnSubmission::new(1, 3, vec![]), TurnSubmission::new(2, 3, vec![])],
    )
    .unwrap();
    let converted = model.map.get(home);
    let new_image = world.resource_mut::<Assets<Image>>().add(Image::default());
    world.resource_mut::<WorldAssets>().images.insert(converted.image(), new_image.clone());
    publish(world, &model, 1);
    // The backend completion may be visible a frame before the local draft projection.
    world.insert_resource(active_projection.clone());
    advance(world, 0.1);
    world.insert_resource(model.map.clone());
    world.get_mut::<Sprite>(sprite).unwrap().image = new_image.clone();
    advance(world, 0.5);
    assert_eq!(world.get::<Sprite>(sprite).unwrap().image, original);
    assert_eq!(world.resource::<TerraformingAppearance>().kind(converted), before_kind);
    let mut effects = world.query::<(&TerraformingEffect, &Sprite)>();
    let reveal_surface =
        effects.iter(world).find(|(effect, _)| effect.layer == Layer::SurfaceReveal).unwrap().1;
    assert_eq!(reveal_surface.image, new_image);
    assert!((0.0..1.0).contains(&reveal_surface.color.alpha()));
    let strength = world.query::<&TerraformingSoundSource>().single(world).unwrap().strength;
    assert!((0.0..1.0).contains(&strength));

    // Focusing the toast midway through the reveal cannot interrupt its timing.
    world.resource_mut::<UiState>().focus_planet = Some(home);
    advance(world, 0.7);
    assert_eq!(world.get::<Sprite>(sprite).unwrap().image, new_image);
    assert_eq!(world.resource::<TerraformingAppearance>().kind(converted), target);
    world.insert_resource(active_projection);
    advance(world, 2.0);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), 0);
    assert_eq!(world.query::<&TerraformingSoundSource>().iter(world).count(), 0);
    assert_eq!(world.get::<Sprite>(sprite).unwrap().image, new_image);
    world.insert_resource(model.map.clone());

    // Clicking the same toast after the reveal, or switching the local viewer in practice,
    // must keep the new artwork without restarting the atmosphere or sound.
    world.resource_mut::<UiState>().focus_planet = Some(home);
    advance(world, 0.2);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), 0);
    assert_eq!(world.get::<Sprite>(sprite).unwrap().image, new_image);
    publish(world, &model, 2);
    advance(world, 0.2);
    assert_eq!(world.query::<&TerraformingEffect>().iter(world).count(), 0);
    assert_eq!(world.query::<&TerraformingSoundSource>().iter(world).count(), 0);
    assert_eq!(world.get::<Sprite>(sprite).unwrap().image, new_image);
}

#[test]
fn terraforming_hover_displays_current_turn_only_for_its_owner() {
    let project = TerraformingProject {
        owner: 1,
        target: PlanetKind::Gas,
        ordered_turn: 7,
        level: 1,
    };
    for (turn, expected) in [(7, "1/4"), (8, "2/4"), (9, "3/4"), (10, "4/4")] {
        assert_eq!(terraforming_hover_counter(project, 1, turn).as_deref(), Some(expected));
        assert_eq!(terraforming_hover_counter(project, 2, turn), None);
    }
    let quick = TerraformingProject {
        level: 5,
        ..project
    };
    assert_eq!(terraforming_hover_counter(quick, 1, 7).as_deref(), Some("1/2"));
    assert_eq!(terraforming_hover_counter(quick, 1, 8).as_deref(), Some("2/2"));
}

#[test]
fn terraforming_counter_inherits_name_style_and_tracks_its_measured_width() {
    let mut model = GameModel::new([41; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let home = model.players[0].home_planet;
    model.map.get_mut(home).terraforming = Some(TerraformingProject {
        owner: 1,
        target: PlanetKind::Gas,
        ordered_turn: 1,
        level: 1,
    });
    let mut world = World::new();
    world.insert_resource(model.map.clone());
    world.insert_resource(model.players[0].clone());
    world.insert_resource(Settings {
        turn: 1,
        ..default()
    });
    world.insert_resource(UiState {
        planet_hover: Some(home),
        ..default()
    });
    let planet = world.spawn(PlanetCmp::new(home)).id();
    let font = TextFont {
        font_size: 30.0.into(),
        ..default()
    };
    let name = world
        .spawn((
            PlanetNameCmp,
            Text2d::new("Theron"),
            font.clone(),
            TextColor(Color::WHITE),
            TextLayoutInfo {
                size: Vec2::new(120.0, 30.0),
                ..default()
            },
            Transform::from_scale(Vec3::splat(0.5)),
            ChildOf(planet),
        ))
        .id();
    world.run_system_once(sync_terraforming_counter).unwrap();
    let counter =
        world.query_filtered::<Entity, With<TerraformingCounter>>().single(&world).unwrap();
    assert_eq!(world.get::<ChildOf>(counter).unwrap().parent(), name);
    assert_eq!(world.get::<TextFont>(counter).unwrap(), &font);
    assert_eq!(world.get::<Anchor>(counter), Some(&Anchor::CENTER_LEFT));
    let transform = world.get::<Transform>(counter).unwrap();
    assert_eq!(transform.translation.truncate(), Vec2::new(69.0, 0.0));
    assert_eq!(transform.scale, Vec3::ONE);
    assert_eq!(world.get::<Text2d>(counter).unwrap().0, "1/4");

    world.get_mut::<TextLayoutInfo>(name).unwrap().size.x = 160.0;
    world.resource_mut::<Settings>().turn = 2;
    world.run_system_once(sync_terraforming_counter).unwrap();
    assert_eq!(world.get::<Transform>(counter).unwrap().translation.x, 89.0);
    assert_eq!(world.get::<Text2d>(counter).unwrap().0, "2/4");

    world.insert_resource(model.players[1].clone());
    world.run_system_once(sync_terraforming_counter).unwrap();
    assert_eq!(world.query::<&TerraformingCounter>().iter(&world).count(), 0);
}
