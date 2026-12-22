use super::*;
use bevy::color::ColorToComponents;
use bevy_kira_audio::AudioSource;

#[cfg(target_os = "windows")]
use crate::core::basis_texture::{BasisTexturePlugin, BasisTextureSettings};
use crate::core::camera::update_parallax;
use crate::core::combat::report::{CombatReport, MissionReport};
use crate::core::constants::{MAX_ZOOM, MIN_ZOOM, WIDTH};
use crate::core::identity::{GameCode, GameId};
use crate::core::map::asteroids::{
    asteroid_position_at_elapsed, recycler_asteroid_target_groups,
    RECYCLER_ASTEROID_MINIMUM_TRAVEL_AU,
};
use crate::core::map::model::SolarCorner;
use crate::core::map::planet::{PlanetKind, ShieldOverloadState};
use crate::core::messages::MessageLevel;
use crate::core::patrols::valid_patrol_target;
use crate::core::player::{PlayerColor, PLAYER_COLOR_PALETTE};
use crate::core::random::DeterministicRngState;
use crate::core::simulation::{GameModel, GameRules, PersistedGame};
use crate::core::terraforming::TerraformingProject;
use crate::core::units::buildings::Building;
use crate::multiplayer::client::{MultiplayerSession, PendingTurnCommands, SubmissionState};
use crate::multiplayer::model::GameRecord;
use crate::test_support::empty_report;

const ASTEROID_BELT_MINIMUM_VISIBLE_COUNT: usize = 16;

#[test]
fn map_pointer_clicks_place_patrols_and_expeditions_in_their_valid_areas() {
    use bevy::camera::RenderTarget;
    use bevy::picking::{
        backend::HitData,
        pointer::{Location, PointerId},
    };
    use bevy::window::WindowRef;
    let mut model = GameModel::new([73; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let center = (1..20)
        .flat_map(|x| (1..20).map(move |y| (x, y)))
        .map(|(x, y)| {
            model.map.rect.min + model.map.rect.size() * Vec2::new(x as f32 / 20.0, y as f32 / 20.0)
        })
        .find(|point| valid_patrol_target(&model.map, home, *point, None))
        .unwrap();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<UiState>()
        .init_resource::<Settings>()
        .add_message::<MessageMsg>()
        .insert_resource(player)
        .insert_resource(model.map)
        .add_systems(Startup, draw_map);
    let window = app.world_mut().spawn(Window::default()).id();
    let camera = app.world_mut().spawn((Camera2d, MainCamera)).id();
    app.update();
    let background = app
        .world_mut()
        .query::<(Entity, &Transform, &ParallaxCmp)>()
        .iter(app.world())
        .find(|(_, transform, _)| transform.translation.z == BACKGROUND_Z)
        .unwrap()
        .0;
    let location = Location {
        target: RenderTarget::Window(WindowRef::Entity(window)).normalize(Some(window)).unwrap(),
        position: Vec2::ZERO,
    };
    for (button, target) in
        [(PointerButton::Secondary, center), (PointerButton::Primary, center + Vec2::splat(0.01))]
    {
        if button == PointerButton::Primary {
            app.world_mut().resource_mut::<UiState>().begin_patrol_selection();
        } else {
            app.world_mut().resource_mut::<UiState>().planet_selected = Some(home);
        }
        app.world_mut().trigger(Pointer::new(
            PointerId::Mouse,
            location.clone(),
            Click {
                button,
                hit: HitData::new(camera, 0.0, Some(target.extend(BACKGROUND_Z)), None),
                duration: Duration::from_millis(50),
                count: 1,
            },
            background,
        ));
        let state = app.world().resource::<UiState>();
        assert!(state.mission);
        assert!(!state.selecting_patrol_zone);
        assert_eq!(state.mission_info.objective, Icon::Patrol);
        assert_eq!(state.mission_info.origin, home);
        assert_eq!(state.mission_info.patrol.as_ref().unwrap().center, target);
        assert_eq!(state.mission_tab, MissionTab::NewMission);
    }

    let planet = app
        .world_mut()
        .query::<(Entity, &PlanetCmp)>()
        .iter(app.world())
        .find(|(_, planet)| planet.id == home)
        .unwrap()
        .0;
    let map = app.world().resource::<Map>();
    let outside = map.rect.max + Vec2::ONE;
    let home_position = map.get(home).position;
    for (entity, target) in [
        (background, map.solar_star_position()),
        (background, outside),
        (background, home_position),
        (planet, home_position),
    ] {
        for button in [PointerButton::Primary, PointerButton::Secondary] {
            app.world_mut().resource_mut::<UiState>().begin_patrol_selection();
            app.world_mut().trigger(Pointer::new(
                PointerId::Mouse,
                location.clone(),
                Click {
                    button,
                    hit: HitData::new(camera, 0.0, Some(target.extend(BACKGROUND_Z)), None),
                    duration: Duration::from_millis(50),
                    count: 1,
                },
                entity,
            ));
            let state = app.world().resource::<UiState>();
            assert!(state.selecting_patrol_zone);
            assert!(!state.mission);
            let messages =
                app.world_mut().resource_mut::<Messages<MessageMsg>>().drain().collect::<Vec<_>>();
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].level, MessageLevel::Error);
            assert!(!messages[0].silent, "invalid placement must still play the error sound");
        }
    }

    // Pressing starts a pan without placing a zone. A drag's release also emits Click, which
    // must leave selection open even when the pointer has returned to its starting position.
    app.world_mut().resource_mut::<UiState>().begin_patrol_selection();
    let before = app.world().get::<Transform>(camera).unwrap().translation;
    let hit = HitData::new(camera, 0.0, Some(center.extend(BACKGROUND_Z)), None);
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Press {
            button: PointerButton::Primary,
            hit: hit.clone(),
            count: 1,
        },
        background,
    ));
    app.world_mut().flush();
    assert!(app.world().resource::<UiState>().selecting_patrol_zone);
    assert!(!app.world().resource::<UiState>().mission);
    assert_eq!(
        app.world().get::<CursorIcon>(window),
        Some(&CursorIcon::System(SystemCursorIcon::Grabbing))
    );
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Drag {
            button: PointerButton::Primary,
            distance: Vec2::new(40.0, 20.0),
            delta: Vec2::new(40.0, 20.0),
        },
        background,
    ));
    assert_ne!(app.world().get::<Transform>(camera).unwrap().translation, before);
    assert!(app.world().resource::<UiState>().selecting_patrol_zone);
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Drag {
            button: PointerButton::Primary,
            distance: Vec2::ZERO,
            delta: Vec2::new(-40.0, -20.0),
        },
        background,
    ));
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Click {
            button: PointerButton::Primary,
            hit: hit.clone(),
            duration: Duration::from_millis(300),
            count: 1,
        },
        background,
    ));
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        DragEnd {
            button: PointerButton::Primary,
            distance: Vec2::ZERO,
        },
        background,
    ));
    app.world_mut().flush();
    assert_eq!(
        app.world().get::<CursorIcon>(window),
        Some(&CursorIcon::System(SystemCursorIcon::Default))
    );
    assert!(app.world().resource::<UiState>().selecting_patrol_zone);
    assert!(!app.world().resource::<UiState>().mission);

    // The next ordinary click is still accepted, at the released location rather than the press.
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Press {
            button: PointerButton::Primary,
            hit: HitData::new(camera, 0.0, Some((center + Vec2::X).extend(BACKGROUND_Z)), None),
            count: 1,
        },
        background,
    ));
    assert!(app.world().resource::<UiState>().selecting_patrol_zone);
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Drag {
            button: PointerButton::Primary,
            distance: Vec2::ONE,
            delta: Vec2::ONE,
        },
        background,
    ));
    app.world_mut().trigger(Pointer::new(
        PointerId::Mouse,
        location.clone(),
        Click {
            button: PointerButton::Primary,
            hit,
            duration: Duration::from_millis(50),
            count: 1,
        },
        background,
    ));
    let state = app.world().resource::<UiState>();
    assert!(!state.selecting_patrol_zone);
    assert!(state.mission);
    assert_eq!(state.mission_info.patrol.as_ref().unwrap().center, center);

    let map = app.world().resource::<Map>();
    let sun = map.solar_star_position();
    let inside_sun = sun - map.solar_corner().x * Vec2::X * (SOLAR_STAR_SIZE * 0.5 - 20.0);
    let near_home = home_position + Vec2::X;
    for (entity, target) in [(background, inside_sun), (planet, near_home)] {
        app.world_mut().resource_mut::<UiState>().begin_space_selection(Icon::Expedition);
        app.world_mut().trigger(Pointer::new(
            PointerId::Mouse,
            location.clone(),
            Click {
                button: PointerButton::Secondary,
                hit: HitData::new(camera, 0.0, Some(target.extend(0.0)), None),
                duration: Duration::from_millis(50),
                count: 1,
            },
            entity,
        ));
        let state = app.world().resource::<UiState>();
        assert!(state.mission && !state.selecting_patrol_zone);
        assert_eq!(state.mission_info.expedition.as_ref().unwrap().center, target);
    }
}

#[test]
fn destruction_animation_hides_the_planet_swap_under_the_blast() {
    let mut planet = Planet::new(0, "Cindra".into(), Vec2::ZERO, false, 1.0);
    let original_image = planet.image();
    planet.destroy();

    assert_eq!(map_planet_image(&planet, true), original_image);
    assert_eq!(map_planet_image(&planet, false), "planet0");

    planet.image = 0;
    assert_eq!(map_planet_image(&planet, true), "planet0");
}

#[test]
fn railgun_strike_icon_appears_for_planets_and_moons_before_a_shot_is_committed() {
    let mut model = GameModel::new(
        [62; 32],
        GameRules {
            player_count: 3,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let origin = player.home_planet;
    let target = model.players[1].home_planet;
    let moon = model.map.moons()[0].id;
    model.map.get_mut(origin).army.insert(Unit::Building(Building::OrbitalRailgun), 1);
    let origin_position = model.map.get(origin).position;
    model.map.get_mut(target).position = origin_position + Vec2::X * Planet::SIZE;
    let moon_world = model.map.get_mut(moon);
    moon_world.owned = None;
    moon_world.controlled = None;
    moon_world.position = origin_position + Vec2::Y * Planet::SIZE;
    let mut pending = PendingTurnCommands {
        turn: model.turn,
        ..default()
    };

    assert!(!railgun_action_available(&model.map, &player, Some(&pending), target, false, false));
    assert!(railgun_action_available(&model.map, &player, Some(&pending), target, true, false));
    assert!(railgun_action_available(&model.map, &player, Some(&pending), target, false, true));
    assert!(railgun_action_available(&model.map, &player, Some(&pending), moon, false, true));
    assert!(pending.push(TurnCommand::FireOrbitalRailguns {
        target: moon,
    }));
    assert!(!railgun_action_available(&model.map, &player, Some(&pending), target, false, true));

    pending.commands.clear();
    model
        .map
        .get_mut(target)
        .army
        .dock_protector(player.id, Army::from([(Unit::Ship(Ship::LightFighter), 1)]));
    model.map.get_mut(target).protection_permissions.insert(player.id);
    assert!(!railgun_action_available(&model.map, &player, Some(&pending), target, false, true));
}

#[test]
fn planet_shortcuts_wrap_and_respect_planet_and_moon_restrictions() {
    let mut model = GameModel::new(
        [63; 32],
        GameRules {
            player_count: 3,
            ..GameRules::default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let origin = player.home_planet;
    let target = model.players[1].home_planet;
    let moon = model.map.moons()[0].id;
    let railgun = Unit::Building(Building::OrbitalRailgun);
    let army = &mut model.map.get_mut(origin).army;
    army.insert(railgun, 1);
    army.insert(Unit::war_sun(), 1);
    army.insert(Unit::probe(), 5);
    let origin_position = model.map.get(origin).position;
    let target_world = model.map.get_mut(target);
    target_world.position = origin_position + Vec2::X * Planet::SIZE;
    target_world.army.insert(Unit::Building(Building::SensorPhalanx), 1);
    let mut intel_report = Some(range_intelligence_report(target_world, &player, 11));
    let moon_world = model.map.get_mut(moon);
    moon_world.owned = None;
    moon_world.controlled = Some(model.players[1].id);
    moon_world.protection_permissions.insert(player.id);
    moon_world.position = origin_position + Vec2::Y * Planet::SIZE;

    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<Settings>()
        .init_resource::<Missions>()
        .init_resource::<MultiplayerSession>()
        .insert_resource(model.map)
        .insert_resource(player)
        .add_systems(Startup, draw_map)
        .add_systems(Update, update_planet_info);
    app.world_mut().spawn((Camera2d, MainCamera));

    let planet_entity = |world: &mut World, id| {
        world
            .query::<(Entity, &PlanetCmp)>()
            .iter(world)
            .find(|(_, planet)| planet.id == id)
            .unwrap()
            .0
    };
    let map_icon = |world: &mut World, id, icon_kind| {
        let planet = planet_entity(world, id);
        world
            .get::<Children>(planet)
            .unwrap()
            .iter()
            .find(|&child| world.get::<Icon>(child) == Some(&icon_kind))
            .unwrap()
    };
    app.update();
    let target_icon = map_icon(app.world_mut(), target, Icon::RailgunStrike);
    assert!(app
        .world_mut()
        .query::<&Icon>()
        .iter(app.world())
        .all(|icon| !matches!(icon, Icon::Patrol | Icon::Expedition | Icon::Intercept)));
    let moon_icon = map_icon(app.world_mut(), moon, Icon::RailgunStrike);
    let destroy_icon = map_icon(app.world_mut(), target, Icon::Destroy);
    let raid_icon = map_icon(app.world_mut(), target, Icon::Raid);
    let sabotage_icon = map_icon(app.world_mut(), target, Icon::Sabotage);
    let moon_raid_icon = map_icon(app.world_mut(), moon, Icon::Raid);
    let moon_sabotage_icon = map_icon(app.world_mut(), moon, Icon::Sabotage);
    for (hovered, always, has_intel, has_railgun, target_count, moon_count) in [
        (None, false, false, true, 0, 0),
        (Some(target), false, false, true, 5, 0),
        (None, true, false, true, 5, 5),
        (Some(target), false, true, true, 6, 0),
        (Some(moon), false, true, true, 0, 5),
        (None, true, true, false, 5, 4),
    ] {
        if let Some(report) = intel_report.take_if(|_| has_intel) {
            app.world_mut().resource_mut::<Player>().push_report(report);
        }
        if !has_railgun {
            app.world_mut().resource_mut::<Map>().get_mut(origin).army.remove(&railgun);
        }
        app.world_mut().resource_mut::<UiState>().planet_hover = hovered;
        app.world_mut().resource_mut::<Settings>().show_info = always;
        app.update();
        for (icon, expected) in [
            (target_icon, has_railgun && target_count > 0),
            (moon_icon, has_railgun && moon_count > 0),
            (destroy_icon, target_count > 0),
            (raid_icon, target_count > 0),
            (sabotage_icon, has_intel && target_count > 0),
            (moon_raid_icon, false),
            (moon_sabotage_icon, false),
        ] {
            assert_eq!(
                app.world().get::<Visibility>(icon) == Some(&Visibility::Inherited),
                expected,
                "hovered={hovered:?}, always={always}, icon={icon:?}"
            );
        }

        for (id, count, rows_per_column) in [(target, target_count, 5), (moon, moon_count, 4)] {
            let entity = planet_entity(app.world_mut(), id);
            let world = app.world();
            let positions = world
                .get::<Children>(entity)
                .unwrap()
                .iter()
                .filter(|&child| {
                    world.get::<Icon>(child).is_some()
                        && world.get::<Visibility>(child) == Some(&Visibility::Inherited)
                })
                .map(|child| world.get::<Transform>(child).unwrap().translation.truncate())
                .collect::<Vec<_>>();
            assert_eq!(positions.len(), count);
            if let Some(first) = positions.first() {
                assert_eq!(first.y, world.resource::<Map>().get(id).size() * 0.4);
                for (index, column) in positions.chunks(rows_per_column).enumerate() {
                    let x = first.x + index as f32 * Icon::SIZE;
                    assert!(column.iter().all(|position| (position.x - x).abs() < 0.001));
                    for (row, position) in column.iter().enumerate() {
                        assert_eq!(position.y, first.y - row as f32 * Icon::SIZE);
                    }
                }
            }
        }
    }

    app.world_mut().resource_mut::<Map>().get_mut(origin).army =
        Army::from([(Unit::Building(Building::MetalMine), 1)]).into();
    app.world_mut().resource_mut::<Settings>().show_info = false;
    app.world_mut().resource_mut::<UiState>().planet_hover = None;
    app.update();
    let origin_entity = planet_entity(app.world_mut(), origin);
    let world = app.world();
    let visible = world
        .get::<Children>(origin_entity)
        .unwrap()
        .iter()
        .filter(|&child| {
            world.get::<Icon>(child).is_some()
                && world.get::<Visibility>(child) == Some(&Visibility::Inherited)
        })
        .collect::<Vec<_>>();
    assert_eq!(visible.len(), 1);
    assert_eq!(world.get::<Icon>(visible[0]), Some(&Icon::Buildings));
    assert_eq!(world.get::<Transform>(visible[0]).unwrap().translation.y, Planet::SIZE * 0.4);
}

/// Finds the defenses spawned by the real map setup without a window or GPU.
fn test_defenses(
    world: &mut World,
    planet: PlanetId,
) -> (Entity, Entity, Entity, Entity, Entity, Entity) {
    let planet = world
        .query::<(Entity, &PlanetCmp)>()
        .iter(world)
        .find(|(_, cmp)| cmp.id == planet)
        .unwrap()
        .0;
    let children = world.get::<Children>(planet).unwrap();
    let shield =
        children.iter().find(|&child| world.get::<PlanetaryShieldCmp>(child).is_some()).unwrap();
    let dock = children.iter().find(|&child| world.get::<SpaceDockCmp>(child).is_some()).unwrap();
    let gate = children.iter().find(|&child| world.get::<JumpGateCmp>(child).is_some()).unwrap();
    let satellite =
        children.iter().find(|&child| world.get::<SolarSatelliteCmp>(child).is_some()).unwrap();
    let relay =
        children.iter().find(|&child| world.get::<CommandRelayCmp>(child).is_some()).unwrap();
    let phalanx =
        children.iter().find(|&child| world.get::<SensorPhalanxCmp>(child).is_some()).unwrap();
    (shield, dock, gate, satellite, relay, phalanx)
}

fn test_satellites(world: &mut World, planet: PlanetId) -> Vec<Entity> {
    let planet = world
        .query::<(Entity, &PlanetCmp)>()
        .iter(world)
        .find(|(_, cmp)| cmp.id == planet)
        .unwrap()
        .0;
    let mut satellites = world
        .get::<Children>(planet)
        .unwrap()
        .iter()
        .filter(|&child| world.get::<SolarSatelliteCmp>(child).is_some())
        .collect::<Vec<_>>();
    satellites.sort_by_key(|entity| world.get::<SolarSatelliteCmp>(*entity).unwrap().level);
    satellites
}

fn test_railgun(world: &mut World, planet: PlanetId) -> Entity {
    let planet = world
        .query::<(Entity, &PlanetCmp)>()
        .iter(world)
        .find(|(_, cmp)| cmp.id == planet)
        .unwrap()
        .0;
    world
        .get::<Children>(planet)
        .unwrap()
        .iter()
        .find(|&child| world.get::<OrbitalRailgunCmp>(child).is_some())
        .unwrap()
}

fn test_phalanxes(world: &mut World, planet: PlanetId) -> Vec<Entity> {
    let planet = world
        .query::<(Entity, &PlanetCmp)>()
        .iter(world)
        .find(|(_, cmp)| cmp.id == planet)
        .unwrap()
        .0;
    let mut drones = world
        .get::<Children>(planet)
        .unwrap()
        .iter()
        .filter(|&child| world.get::<SensorPhalanxCmp>(child).is_some())
        .collect::<Vec<_>>();
    drones.sort_by_key(|entity| world.get::<SensorPhalanxCmp>(*entity).unwrap().index);
    drones
}

#[test]
fn ambience_wraps_stars_around_the_camera_without_moving_worlds() {
    let mut app = App::new();
    app.init_resource::<Time>().add_systems(Update, animate_map_ambience);
    app.world_mut().spawn((MainCamera, Transform::from_xyz(4_000.0, 0.0, 1.0)));
    let layer = app
        .world_mut()
        .spawn((ParallaxCmp::new(0.0, 1.0, 0.0, Vec2::ZERO), Transform::default()))
        .id();
    let star = app
        .world_mut()
        .spawn((
            AmbientStarCmp {
                anchor: Vec2::new(-2_000.0, 0.0),
                phase: -PI * 0.5,
                speed: 0.0,
                base_alpha: 0.6,
                minimum_alpha: 0.0,
                pulse_power: 3.4,
            },
            Sprite::default(),
            Transform::from_xyz(-2_000.0, 0.0, 0.0),
        ))
        .id();
    app.world_mut().entity_mut(layer).add_child(star);
    let planet_position = Vec3::new(123.0, 456.0, PLANET_Z);
    let planet = app
        .world_mut()
        .spawn((
            PlanetCmp::new(0),
            PlanetAmbienceCmp {
                phase: 0.0,
                minimum_brightness: 0.9,
            },
            Sprite::default(),
            Transform::from_translation(planet_position),
        ))
        .id();

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();

    let star_x = app.world().get::<Transform>(star).unwrap().translation.x;
    assert!((star_x - 4_000.0).abs() <= AMBIENT_STAR_FIELD_SIZE.x * 0.5);
    assert_eq!(app.world().get::<Sprite>(star).unwrap().color.alpha(), 0.0);
    assert_eq!(app.world().get::<Transform>(planet).unwrap().translation, planet_position);
    let brightness = app.world().get::<Sprite>(planet).unwrap().color.to_srgba().red;
    assert!(brightness > 0.9 && brightness < 1.0);
}

#[test]
fn comet_streaks_fade_at_both_ends_and_keep_occasional_timing_bounded() {
    assert_eq!(comet_visibility(0.0), 0.0);
    assert_eq!(comet_visibility(1.0), 0.0);
    assert!(comet_visibility(0.2) > 0.99);
    assert!(comet_visibility(0.5) > 0.99);

    for sequence in 0..1_000 {
        let delay = next_comet_delay(sequence);
        assert!((1.4..=27.0).contains(&delay));
    }
}

#[test]
fn pulsars_flare_briefly_and_relocate_while_dark() {
    assert_eq!(pulsar_visibility(0.0), 0.0);
    assert!(pulsar_visibility(0.12) > 0.99);
    assert_eq!(pulsar_visibility(0.5), 0.0);
    assert_eq!(pulsar_visibility(1.0), 0.0);

    let first = pulsar_anchor(0x1234_5678, 0);
    let second = pulsar_anchor(0x1234_5678, 1);
    assert_ne!(first, second);
    assert!(first.x.abs() <= AMBIENT_PULSAR_FIELD_SIZE.x * 0.5);
    assert!(first.y.abs() <= AMBIENT_PULSAR_FIELD_SIZE.y * 0.5);
}

#[test]
fn scenery_keeps_the_sun_at_the_arc_origin_and_the_landmark_inside_the_opposite_edge() {
    let map = Map {
        rect: Rect::new(-1_600.0, -900.0, 1_600.0, 900.0),
        solar_corner: SolarCorner::BottomLeft,
        planets: Vec::new(),
    };
    let corner = map_scenery_corner(&map);
    let sun_corner_position = map_corner(&map, corner);
    let position = solar_star_position(&map);
    let outside = (position - sun_corner_position) * corner;
    assert!(outside.x > 0.0 && outside.y > 0.0);
    let radius = SOLAR_STAR_SIZE * 0.5;
    assert!(outside.x < radius && outside.y < radius);
    assert!(outside.x < radius * 0.25 && outside.y < radius * 0.25);

    let celestial = celestial_position(&map, CelestialKind::BlackHole);
    let opposite_edge_x = if corner.x > 0.0 {
        map.rect.min.x
    } else {
        map.rect.max.x
    };
    let black_hole_width = CELESTIAL_SIZE.x * CelestialKind::BlackHole.size_scale();
    assert!((celestial.x - opposite_edge_x).abs() >= black_hole_width * 0.5);
    assert!((celestial.x - opposite_edge_x).abs() <= black_hole_width * 0.5 + CELESTIAL_MAP_MARGIN);
    assert!((celestial.x - map.rect.center().x) * corner.x < 0.0);
    assert!(map.rect.contains(celestial));
    const { assert!(CELESTIAL_SIZE.x < SOLAR_STAR_SIZE * 0.5) };

    for sample in 0..=200 {
        let elapsed = sample as f32 * SOLAR_STAR_FRAME_SECONDS / 20.0;
        let alphas = (0..SOLAR_STAR_FRAME_COUNT)
            .map(|frame| solar_star_frame_alpha(frame, elapsed))
            .collect::<Vec<_>>();
        assert!((alphas.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(alphas.iter().filter(|&&alpha| alpha > 0.0).count() <= 2);
    }

    for kind in CelestialKind::ALL {
        for sample in 0..=200 {
            let elapsed = sample as f32 * kind.frame_seconds() * kind.frame_count() as f32 / 200.0;
            let states =
                [celestial_frame_state(kind, 0, elapsed), celestial_frame_state(kind, 1, elapsed)];
            let alphas = states.map(|(_, alpha)| alpha);
            assert!((alphas.iter().sum::<f32>() - kind.opacity()).abs() < 1e-5);
            assert!(states.iter().all(|(frame, _)| *frame < kind.frame_count()));
            assert_eq!(states[1].0, (states[0].0 + 1) % kind.frame_count());
        }
        assert_ne!(
            celestial_frame_state(kind, 0, 0.0).0,
            celestial_frame_state(kind, 0, kind.frame_seconds()).0
        );
        let duration = kind.frame_count() as f32 * kind.frame_seconds();
        assert_eq!(celestial_frame_state(kind, 0, duration), celestial_frame_state(kind, 0, 0.0));
    }
}

#[test]
fn scenery_varies_between_maps_and_survives_save_roundtrips_and_world_changes() {
    let mut selections = Vec::new();
    for seed in 0..64 {
        let mut map = GameModel::new([seed; 32], GameRules::default()).unwrap().map;
        let selection = map_scenery_selection(&map);
        let corner = map_scenery_corner(&map);
        if !selections.contains(&selection) {
            selections.push(selection);
        }
        let saved = serde_json::to_string(&map).unwrap();
        let restored: Map = serde_json::from_str(&saved).unwrap();
        assert_eq!(selection, map_scenery_selection(&restored));
        assert_eq!(corner, map_scenery_corner(&restored));
        for planet in &mut map.planets {
            planet.is_destroyed = true;
            planet.owned = None;
            planet.controlled = None;
            planet.name = "Changed after a turn".into();
            planet.army.clear();
        }
        assert_eq!(selection, map_scenery_selection(&map));
        assert_eq!(corner, map_scenery_corner(&map));
    }
    for kind in CelestialKind::ALL {
        assert!(selections.contains(&kind));
    }
    assert_eq!(selections.len(), 3);
}

#[test]
fn asteroid_belt_forms_one_complete_circle_with_photographic_cutouts_and_visible_tumbling() {
    let map = GameModel::new([29; 32], GameRules::default()).unwrap().map;
    let layout = asteroid_belt_layout(&map).unwrap();
    let base_count = asteroid_belt_asteroid_count(layout.radius);
    let expected_count = asteroid_belt_placements(&map, layout).len();
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<Assets<Image>>()
        .insert_resource(map)
        .add_systems(
            Startup,
            |mut commands: Commands, map: Res<Map>, mut images: ResMut<Assets<Image>>| {
                let images = [
                    images.add(Image::default()),
                    images.add(Image::default()),
                    images.add(Image::default()),
                    images.add(Image::default()),
                ];
                spawn_asteroid_belt(&mut commands, &map, &images);
            },
        )
        .add_systems(Update, animate_asteroid_belts);
    app.update();

    let before = {
        let world = app.world_mut();
        let belts =
            world.query_filtered::<Entity, With<AsteroidBeltCmp>>().iter(world).collect::<Vec<_>>();
        assert_eq!(belts.len(), 1, "a map must spawn exactly one asteroid belt");
        assert!(world.get::<Children>(belts[0]).is_none());
        let asteroid_entities =
            world.query_filtered::<Entity, With<AsteroidCmp>>().iter(world).collect::<Vec<_>>();
        assert_eq!(asteroid_entities.len(), expected_count);
        assert!(asteroid_entities.iter().all(|entity| world.get::<ChildOf>(*entity).is_none()));
        let planets = world
            .resource::<Map>()
            .planets()
            .into_iter()
            .map(|planet| (planet.position, planet.size() * 0.5))
            .collect::<Vec<_>>();
        let mut asteroids =
            world.query_filtered::<(Entity, &Transform, &Pickable, &Sprite), With<AsteroidCmp>>();
        let mut image_ids = Vec::new();
        let mut phases = Vec::new();
        let asteroids = asteroids
            .iter(world)
            .map(|(entity, transform, pickable, sprite)| {
                assert_eq!(*pickable, Pickable::IGNORE);
                assert!(transform.translation.z < PLANET_Z);
                assert!(transform.translation.z > VORONOI_Z);
                assert_eq!(transform.translation.z, ASTEROID_BELT_DEPTH);
                assert!(
                    (0.0..=ASTEROID_MAXIMUM_RADIUS * 2.0).contains(&sprite.custom_size.unwrap().x)
                );
                assert!(
                    sprite.custom_size.unwrap().x
                        >= ASTEROID_MINIMUM_DIAMETER.min(layout.maximum_asteroid_diameter),
                    "asteroid cutout is too small to remain legible at strategic camera scales"
                );
                assert_eq!(sprite.color, ASTEROID_TINT);
                let tint = sprite.color.to_srgba();
                assert!((0.5..0.6).contains(&tint.red));
                assert!(tint.red > tint.green && tint.green > tint.blue);
                assert!(tint.alpha >= 0.9);
                for (planet_position, planet_radius) in &planets {
                    let asteroid_radius = sprite.custom_size.unwrap().x
                        * 0.5
                        * ASTEROID_MAX_RENDER_SCALE
                        * ASTEROID_TUMBLE_SCALE_MARGIN;
                    assert!(
                        transform.translation.truncate().distance(*planet_position)
                            > planet_radius + asteroid_radius + ASTEROID_PLANET_CLEARANCE - 2.0
                    );
                }
                assert!(world.get::<Children>(entity).is_none());
                if !image_ids.contains(&sprite.image.id()) {
                    image_ids.push(sprite.image.id());
                }
                phases.push(
                    world.get::<AsteroidCmp>(entity).unwrap().placement.phase.rem_euclid(TAU),
                );
                (entity, *transform)
            })
            .collect::<Vec<_>>();
        assert_eq!(image_ids.len(), 4);
        phases.sort_by(f32::total_cmp);
        let largest_gap = phases
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .chain(std::iter::once(phases[0] + TAU - phases[phases.len() - 1]))
            .fold(0.0_f32, f32::max);
        let base_spacing = TAU / base_count as f32;
        let maximum_planet_gap = 2.0
            * ((Planet::SIZE * 0.5
                + layout.maximum_asteroid_diameter
                    * 0.5
                    * ASTEROID_MAX_RENDER_SCALE
                    * ASTEROID_TUMBLE_SCALE_MARGIN
                + ASTEROID_PLANET_CLEARANCE
                + ASTEROID_MAXIMUM_WOBBLE)
                / (layout.radius - layout.radial_half_width))
                .asin()
            + base_spacing * 2.25;
        assert!(
            largest_gap < maximum_planet_gap,
            "belt gap {largest_gap} exceeds one planet's clearance arc {maximum_planet_gap}"
        );
        asteroids
    };
    assert_eq!(before.len(), expected_count);

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    assert!(before.iter().any(|(entity, transform)| {
        app.world().get::<Transform>(*entity).unwrap().translation.distance(transform.translation)
            > 0.5
    }));
    let center = app.world().resource::<Map>().solar_star_position();
    assert!(before.iter().all(|(entity, transform)| {
        let start_angle = (transform.translation.truncate() - center).to_angle();
        let end_angle = (app.world().get::<Transform>(*entity).unwrap().translation.truncate()
            - center)
            .to_angle();
        ((end_angle - start_angle + PI).rem_euclid(TAU) - PI - ASTEROID_BELT_ANGULAR_SPEED).abs()
            < 0.001
    }));
    let map = app.world().resource::<Map>();
    let layout = shared_asteroid_belt_layout(map).unwrap();
    let shared_placements = shared_asteroid_belt_placements(map, layout);
    let elapsed = app.world().resource::<Time>().elapsed_secs();
    assert!(before.iter().all(|(entity, _)| {
        let asteroid = app.world().get::<AsteroidCmp>(*entity).unwrap();
        let placement = shared_placements
            .iter()
            .find(|placement| {
                placement.phase.to_bits() == asteroid.placement.phase.to_bits()
                    && placement.radius.to_bits() == asteroid.placement.radius.to_bits()
            })
            .unwrap();
        let expected = asteroid_position_at_elapsed(map, placement, elapsed);
        app.world().get::<Transform>(*entity).unwrap().translation.truncate().distance(expected)
            < 0.001
    }));
    assert!(before.iter().any(|(entity, transform)| {
        app.world().get::<Transform>(*entity).unwrap().rotation.angle_between(transform.rotation)
            > 0.08
    }));
    const {
        assert!(ASTEROID_BASE_RENDER_SCALE > 1.0);
        assert!(ASTEROID_MAX_RENDER_SCALE > ASTEROID_BASE_RENDER_SCALE);
    }
    assert_eq!(asteroid_render_scale(ASTEROID_REFERENCE_CAMERA_SCALE), ASTEROID_BASE_RENDER_SCALE);
    assert_eq!(asteroid_render_scale(MAX_ZOOM), ASTEROID_MAX_RENDER_SCALE);
}

#[test]
fn orbiting_asteroid_remains_visible_when_a_planet_is_moved_into_its_orbit() {
    let map = GameModel::new([29; 32], GameRules::default()).unwrap().map;
    let layout = asteroid_belt_layout(&map).unwrap();
    let placement = asteroid_belt_placements(&map, layout)[0];
    let planet_id = map.planets()[0].id;
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<Assets<Image>>()
        .insert_resource(map)
        .add_systems(
            Startup,
            |mut commands: Commands, map: Res<Map>, mut images: ResMut<Assets<Image>>| {
                let images = [images.add(Image::default())];
                spawn_asteroid_belt(&mut commands, &map, &images);
            },
        )
        .add_systems(Update, animate_asteroid_belts);
    app.update();

    let entity = {
        let world = app.world_mut();
        world
            .query::<(Entity, &AsteroidCmp)>()
            .iter(world)
            .find_map(|(entity, asteroid)| {
                (asteroid.placement.phase.to_bits() == placement.phase.to_bits()).then_some(entity)
            })
            .unwrap()
    };
    assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));

    let position = asteroid_position_at_elapsed(app.world().resource::<Map>(), &placement, 1.0);
    app.world_mut().resource_mut::<Map>().get_mut(planet_id).position = position;
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));
}

#[test]
fn local_practice_map_draw_spawns_one_visible_asteroid_belt_immediately() {
    let rules = GameRules {
        player_count: 1,
        practice_mode: true,
        ..default()
    };
    let mut model = GameModel::new([29; 32], rules).unwrap();
    model.start().unwrap();
    let map = model.map.clone();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<WorldAssets>()
        .insert_resource(map.clone())
        .insert_resource(model.players[0].clone())
        .add_systems(Startup, draw_map);
    app.world_mut().spawn((Camera2d, MainCamera));

    app.update();

    let world = app.world_mut();
    assert_eq!(world.query_filtered::<Entity, With<AsteroidBeltCmp>>().iter(world).count(), 1);
    let visible = world
        .query_filtered::<(&Transform, &Sprite), With<AsteroidCmp>>()
        .iter(world)
        .filter(|(transform, sprite)| {
            let margin = sprite.custom_size.unwrap().x * 0.5 + ASTEROID_MAXIMUM_WOBBLE;
            let position = transform.translation.truncate();
            position.x - margin >= map.rect.min.x
                && position.x + margin <= map.rect.max.x
                && position.y - margin >= map.rect.min.y
                && position.y + margin <= map.rect.max.y
        })
        .count();
    assert!(visible >= ASTEROID_BELT_MINIMUM_VISIBLE_COUNT);
}

/// Explicit GPU visual review of asteroid spacing against the surrounding planets.
#[test]
#[ignore = "renders a complete asteroid belt with a local GPU"]
#[cfg(target_os = "windows")]
fn render_asteroid_belt_preview() {
    use bevy::camera::RenderTarget;
    use bevy::render::{
        render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages},
        view::screenshot::{save_to_disk, Screenshot},
        RenderPlugin,
    };
    use bevy::window::ExitCondition;
    use bevy::winit::WinitPlugin;

    let output = "target/asteroid-belt-preview.png";
    let _ = std::fs::remove_file(output);
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin {
                file_path: format!("{}/assets-runtime", env!("CARGO_MANIFEST_DIR")),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .disable::<WinitPlugin>(),
    )
    .add_plugins(BasisTexturePlugin);
    app.finish();
    app.cleanup();

    let images = ASTEROID_IMAGE_NAMES
        .iter()
        .map(|name| {
            app.world()
                .resource::<AssetServer>()
                .load_builder()
                .with_settings(|settings: &mut BasisTextureSettings| {
                    settings.linear_filtering = true
                })
                .load(format!("images/ambient/{name}.basisu.ktx2"))
        })
        .collect::<Vec<Handle<Image>>>();
    let mut render_image = Image::new_uninit(
        Extent3d {
            width: 1536,
            height: 888,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    render_image.texture_descriptor.usage |= TextureUsages::RENDER_ATTACHMENT;
    let target = app.world_mut().resource_mut::<Assets<Image>>().add(render_image);
    let rules = GameRules {
        planets_per_player: 5,
        moons_percent: 30,
        player_count: 3,
        practice_mode: true,
        ..default()
    };
    let seed = DeterministicRngState::from_u64(1841).seed;
    let model = GameModel::new(seed, rules).unwrap();
    let mut projection = OrthographicProjection::default_2d();
    projection.scale = MAX_ZOOM;
    app.world_mut().spawn((
        Camera2d,
        RenderTarget::Image(target.clone().into()),
        Projection::Orthographic(projection),
        Transform::from_translation(
            model.map.get(model.players[0].home_planet).position.extend(1000.0),
        ),
    ));
    let layout = asteroid_belt_layout(&model.map).unwrap();
    let center = model.map.solar_star_position();
    app.insert_resource(ClearColor(Color::srgb(0.018, 0.02, 0.033)));
    for (index, placement) in asteroid_belt_placements(&model.map, layout).into_iter().enumerate() {
        app.world_mut().spawn((
            Sprite {
                image: images[index % images.len()].clone(),
                custom_size: Some(Vec2::splat(placement.diameter * ASTEROID_MAX_RENDER_SCALE)),
                color: ASTEROID_TINT,
                ..default()
            },
            Transform::from_translation(
                (center + Vec2::from_angle(placement.phase) * placement.radius).extend(1.0),
            )
            .with_rotation(Quat::from_rotation_z(placement.phase)),
        ));
    }
    for planet in model.map.planets() {
        let image = app
            .world()
            .resource::<AssetServer>()
            .load(format!("images/planets/{}.basisu.ktx2", planet.image()));
        app.world_mut().spawn((
            Sprite {
                image,
                custom_size: Some(Vec2::splat(planet.size())),
                ..default()
            },
            Transform::from_translation(planet.position.extend(2.0)),
        ));
    }
    for frame in 0..90 {
        if frame == 60 {
            app.world_mut().spawn(Screenshot::image(target.clone())).observe(save_to_disk(output));
        }
        app.update();
    }
    assert!(std::path::Path::new(output).exists());
}

#[test]
fn recycler_craft_and_scans_require_ownership_or_a_stationed_fleet() {
    let mut model = GameModel::new([29; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let recycler_elapsed = 1.0;
    // Match the animated positions consumed by `animate_recyclers`; the canonical positions can
    // select a rock that has drifted just outside presentation range by this test frame.
    let asteroid_layout =
        asteroid_belt_layout(&model.map).expect("map should have an asteroid belt");
    let asteroid_placements = asteroid_belt_placements(&model.map, asteroid_layout);
    let planet_id = *recycler_asteroid_target_groups_at_elapsed(
        &model.map,
        &asteroid_placements,
        recycler_elapsed,
    )
    .keys()
    .find(|id| **id != player.home_planet)
    .expect("map should have a world near an asteroid");
    let local = player.id;
    let enemy = model.players[1].id;
    let recycler_unit = Unit::Building(Building::Recycler);
    let planet = model.map.get_mut(planet_id);
    planet.owned = Some(enemy);
    planet.controlled = Some(enemy);
    planet.army = Army::from([(recycler_unit, 2)]).into();
    let report = MissionReport {
        id: 1,
        turn: 1,
        scout_probes: 1_000_000,
        surviving_defender: planet.army.clone(),
        destination_owned: planet.owned,
        destination_controlled: planet.controlled,
        ..empty_report(
            Mission {
                owner: local,
                origin: player.home_planet,
                destination: planet_id,
                objective: Icon::Spy,
                ..default()
            },
            planet.clone(),
        )
    };
    // Live observation must also show upgrades made since the spy report.
    planet.army.insert(recycler_unit, 3);
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<Settings>()
        .init_resource::<MultiplayerSession>()
        .init_resource::<Missions>()
        .init_resource::<Assets<ColorMaterial>>()
        .insert_resource(model.map)
        .insert_resource(player)
        .add_systems(Update, animate_recyclers);
    app.world_mut().spawn((
        MainCamera,
        Projection::Orthographic(OrthographicProjection {
            scale: 0.5,
            ..OrthographicProjection::default_2d()
        }),
    ));
    let mut markers = Vec::new();
    for level in 1..=Building::MAX_LEVEL {
        let craft = app
            .world_mut()
            .spawn((
                RecyclerCmp {
                    planet: planet_id,
                    level,
                    phase: 0.4,
                },
                Sprite::default(),
                Transform::default(),
                Visibility::Hidden,
            ))
            .id();
        let material = app.world_mut().resource_mut::<Assets<ColorMaterial>>().add(Color::WHITE);
        let scan = app
            .world_mut()
            .spawn((
                RecyclerScanCmp {
                    planet: planet_id,
                    recycler_level: level,
                    pulse_offset: 0.0,
                },
                MeshMaterial2d(material),
                Transform::default(),
                Visibility::Hidden,
            ))
            .id();
        markers.push((level, craft, scan));
    }
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(recycler_elapsed));
    let assert_visible_levels = |app: &mut App, count: usize| {
        app.update();
        for (level, craft, scan) in &markers {
            let expected = if *level <= count {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            assert_eq!(app.world().get::<Visibility>(*craft), Some(&expected));
            assert_eq!(app.world().get::<Visibility>(*scan), Some(&expected));
        }
    };
    assert_visible_levels(&mut app, 0);
    app.world_mut().resource_mut::<Player>().push_report(report);
    assert_visible_levels(&mut app, 0);

    // An invitation or a fleet still travelling there does not grant local observation.
    app.world_mut().resource_mut::<Map>().get_mut(planet_id).protection_permissions.insert(local);
    app.world_mut().resource_mut::<Missions>().0.push(Mission {
        owner: local,
        destination: planet_id,
        objective: Icon::Protect,
        army: Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
        ..default()
    });
    assert_visible_levels(&mut app, 0);

    for (owner, controller, stationed_player, controller_ships, expected) in [
        (enemy, enemy, Some(enemy), 0, 0),
        (enemy, enemy, Some(local), 0, 3),
        (enemy, enemy, None, 0, 0),
        (local, enemy, None, 0, 3),
        (enemy, local, None, 1, 3),
        (enemy, local, None, 0, 0),
    ] {
        {
            let mut map = app.world_mut().resource_mut::<Map>();
            let planet = map.get_mut(planet_id);
            planet.owned = Some(owner);
            planet.controlled = Some(controller);
            planet.army.clear_protectors();
            planet.army.insert(Unit::Ship(Ship::LightFighter), controller_ships);
            if let Some(protector) = stationed_player {
                planet.dock_protecting_fleet(
                    protector,
                    Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
                );
            }
        }
        assert_visible_levels(&mut app, expected);
    }
    {
        let mut map = app.world_mut().resource_mut::<Map>();
        let planet = map.get_mut(planet_id);
        planet.control(local);
        planet.army.insert(Unit::Ship(Ship::LightFighter), 1);
    }
    assert_visible_levels(&mut app, 0);
    app.world_mut().resource_mut::<Map>().get_mut(planet_id).colonize(local);
    assert_visible_levels(&mut app, 3);
    {
        let mut map = app.world_mut().resource_mut::<Map>();
        let planet = map.get_mut(planet_id);
        planet.owned = Some(enemy);
        planet.controlled = Some(local);
        planet.army.insert(Unit::Ship(Ship::LightFighter), 0);
    }
    let world = app.world();
    assert_eq!(
        world
            .resource::<Player>()
            .last_info(world.resource::<Map>().get(planet_id), &[])
            .unwrap()
            .army
            .amount(&recycler_unit),
        2,
        "hiding craft must preserve the recycler level learned by spying"
    );
    app.world_mut().resource_mut::<Player>().reports.clear();
    {
        let mut map = app.world_mut().resource_mut::<Map>();
        let planet = map.get_mut(planet_id);
        planet.controlled = Some(enemy);
        planet.dock_protecting_fleet(local, Army::from([(Unit::Ship(Ship::LightFighter), 1)]));
    }
    assert_visible_levels(&mut app, 3);
    app.world_mut().resource_mut::<Map>().get_mut(planet_id).destroy();
    assert_visible_levels(&mut app, 0);
}

#[test]
fn two_safe_asteroids_are_assigned_to_distinct_recycler_workers() {
    let map = GameModel::new([29; 32], GameRules::default()).unwrap().map;
    let layout = asteroid_belt_layout(&map).unwrap();
    let placements = asteroid_belt_placements(&map, layout);
    let target_groups = recycler_asteroid_target_groups_at_elapsed(&map, &placements, 0.0);
    let (&planet_id, targets) =
        target_groups.iter().find(|(_, targets)| targets.len() >= 2).unwrap();
    let mut assignments = BTreeMap::<(PlanetId, usize), RecyclerAsteroidAssignment>::new();
    let assign =
        |level, assignments: &mut BTreeMap<(PlanetId, usize), RecyclerAsteroidAssignment>| {
            assigned_recycler_asteroid_target(
                &map,
                &placements,
                assignments,
                Some(&targets[..2]),
                &RecyclerCmp {
                    planet: planet_id,
                    level,
                    phase: 0.0,
                },
                0,
                0.0,
            )
            .unwrap()
        };
    assert_ne!(assign(1, &mut assignments), assign(2, &mut assignments));

    let first_trip = assign(1, &mut assignments);
    let marker = RecyclerCmp {
        planet: planet_id,
        level: 1,
        phase: 0.0,
    };
    let next_trip = assigned_recycler_asteroid_target(
        &map,
        &placements,
        &mut assignments,
        Some(&targets[..1]),
        &marker,
        1,
        0.0,
    )
    .unwrap();
    assert_eq!(next_trip.0, first_trip.1, "the crossing destination must remain locked");
}

#[test]
fn recycler_flies_directly_between_the_center_and_target_without_stopping_at_the_trip_boundary() {
    let target = Vec2::new(190.0, 130.0);
    let next_target = Vec2::new(-210.0, 70.0);
    let later_target = Vec2::new(150.0, -200.0);
    assert_eq!(recycler_position(target, next_target, 0.30), target);
    assert_eq!(recycler_position(target, next_target, 0.62), target);
    assert_eq!(recycler_position(target, next_target, RECYCLER_LANDING_CYCLE), Vec2::ZERO);
    let mut previous_distance = target.length();
    for step in 1..=300 {
        let cycle = 0.62 + (RECYCLER_LANDING_CYCLE - 0.62) * step as f32 / 300.0;
        let position = recycler_position(target, next_target, cycle);
        assert!(position.length() <= previous_distance);
        assert!(position.perp_dot(target.normalize()).abs() < 0.001);
        previous_distance = position.length();
    }
    previous_distance = 0.0;
    for step in 1..=380 {
        let cycle = RECYCLER_LANDING_CYCLE + 0.38 * step as f32 / 380.0;
        let position = if cycle < 1.0 {
            recycler_position(target, next_target, cycle)
        } else {
            recycler_position(next_target, later_target, cycle - 1.0)
        };
        assert!(position.length() > previous_distance, "launch must keep moving outward");
        assert!(position.perp_dot(next_target.normalize()).abs() < 0.001);
        previous_distance = position.length();
    }

    let step = 0.0005;
    let before = recycler_position(target, next_target, 1.0 - step);
    let boundary = recycler_position(next_target, later_target, 0.0);
    let after = recycler_position(next_target, later_target, step);
    let incoming_velocity = (boundary - before) / step;
    let outgoing_velocity = (after - boundary) / step;
    assert!(incoming_velocity.length() > next_target.length());
    assert!(incoming_velocity.distance(outgoing_velocity) < incoming_velocity.length() * 0.02);
    let before_heading = Quat::from_rotation_z(recycler_heading(target, next_target, 1.0 - step));
    let after_heading = Quat::from_rotation_z(recycler_heading(next_target, later_target, step));
    assert!(before_heading.angle_between(after_heading) < 0.001);
}

#[test]
fn recycler_shrinks_on_landing_and_grows_on_launch_for_asteroids_and_debris() {
    let mut model = GameModel::new([29; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let elapsed = 1.0;
    let layout = asteroid_belt_layout(&model.map).unwrap();
    let placements = asteroid_belt_placements(&model.map, layout);
    let planet_id = *recycler_asteroid_target_groups_at_elapsed(&model.map, &placements, elapsed)
        .keys()
        .next()
        .unwrap();
    let player = model.players[0].clone();
    let planet = model.map.get_mut(planet_id);
    planet.colonize(player.id);
    planet.army.insert(Unit::Building(Building::Recycler), 1);
    let radius = planet.size() * 0.5;
    let battle = MissionReport {
        turn: model.turn as usize,
        combat_report: Some(CombatReport::default()),
        ..empty_report(
            Mission {
                owner: player.id,
                origin: player.home_planet,
                destination: planet_id,
                objective: Icon::Attack,
                army: Army::from([(Unit::Ship(Ship::LightFighter), 1)]),
                ..default()
            },
            planet.clone(),
        )
    };
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<MultiplayerSession>()
        .init_resource::<Assets<ColorMaterial>>()
        .insert_resource(Settings {
            turn: model.turn as usize,
            ..default()
        })
        .insert_resource(model.map)
        .insert_resource(player)
        .add_systems(Update, animate_recyclers);
    app.world_mut().spawn((
        MainCamera,
        Projection::Orthographic(OrthographicProjection {
            scale: 0.5,
            ..OrthographicProjection::default_2d()
        }),
    ));
    let craft = app
        .world_mut()
        .spawn((
            RecyclerCmp {
                planet: planet_id,
                level: 1,
                phase: 0.0,
            },
            Sprite::default(),
            Transform::default(),
            Visibility::Hidden,
        ))
        .id();
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(elapsed));

    for debris in [false, true] {
        if debris {
            app.world_mut().resource_mut::<Player>().push_report(battle.clone());
        }
        let mut scales = Vec::new();
        for cycle in [0.0, 0.4, 0.84, 0.86, 0.88, 0.90, 0.92, 0.94, 0.96, 0.98, 0.9999, 1.0001] {
            // Keep the asteroid positions fixed while sampling both sides of the trip boundary.
            app.world_mut().get_mut::<RecyclerCmp>(craft).unwrap().phase =
                1.0 + cycle - elapsed / RECYCLER_CYCLE_SECONDS;
            app.update();
            assert_eq!(app.world().get::<Visibility>(craft), Some(&Visibility::Inherited));
            let transform = app.world().get::<Transform>(craft).unwrap();
            let distance = transform.translation.truncate().length();
            let scale = transform.scale.x;
            assert_eq!(transform.scale, Vec3::splat(scale));
            if distance >= radius {
                assert_eq!(scale, 1.0, "craft must reach full size at the planet boundary");
            } else {
                assert!((0.0..1.0).contains(&scale));
                assert!(transform.translation.z > 0.0, "landings must render over the planet");
            }
            if (cycle - 0.92_f32).abs() < 0.0001 {
                assert!(distance < 0.001, "the landing route must reach the center");
                assert!(scale < 0.0001, "craft must disappear at the center");
            }
            if cycle == 0.4 {
                let expected_depth = if debris {
                    RECYCLER_DEPTH
                } else {
                    RECYCLER_ASTEROID_DEPTH
                };
                assert!(
                    (transform.translation.z - expected_depth).abs() < 0.0001,
                    "cruising craft must retain their salvage source's rendering layer"
                );
            }
            scales.push(scale);
        }
        assert!(scales[2..=6].windows(2).all(|pair| pair[0] >= pair[1]));
        assert!(scales[6..].windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(scales[4] > scales[5] && scales[5] > scales[6]);
        assert!(scales[6] < scales[7] && scales[7] < scales[8]);

        let mut transforms = Vec::new();
        for cycle in [0.9990, 0.9995, 1.0, 1.0005, 1.0010] {
            app.world_mut().get_mut::<RecyclerCmp>(craft).unwrap().phase =
                1.0 + cycle - elapsed / RECYCLER_CYCLE_SECONDS;
            app.update();
            transforms.push(*app.world().get::<Transform>(craft).unwrap());
        }
        let incoming_velocity = (transforms[2].translation - transforms[1].translation) / 0.0005;
        let outgoing_velocity = (transforms[3].translation - transforms[2].translation) / 0.0005;
        assert!(incoming_velocity.length() > Planet::SIZE, "launch must not pause near the planet");
        assert!(incoming_velocity.distance(outgoing_velocity) < incoming_velocity.length() * 0.02,
            "launch must retain its position, direction and speed when the target assignment advances");
        assert!(transforms[1].rotation.angle_between(transforms[3].rotation) < 0.001);
    }
}

#[test]
fn recycler_levels_add_staggered_workers_that_split_between_nearby_asteroids() {
    let mut model = GameModel::new([29; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let static_target_groups = recycler_asteroid_target_groups(&model.map);
    let layout = asteroid_belt_layout(&model.map).unwrap();
    let placements = asteroid_belt_placements(&model.map, layout);
    let target_groups = recycler_asteroid_target_groups_at_elapsed(&model.map, &placements, 0.0);
    let (&planet_id, asteroid_targets) = target_groups
        .iter()
        .find(|(_, targets)| targets.len() >= 4)
        .expect("map should have a world near at least four asteroids");
    assert_ne!(asteroid_targets[0], asteroid_targets[1]);
    let first_asteroid = asteroid_targets[0];
    let asteroid_targets = asteroid_targets.clone();
    let idle_planet_id = model
        .map
        .planets()
        .into_iter()
        .find(|planet| !planet.is_moon() && !static_target_groups.contains_key(&planet.id))
        .map(|planet| planet.id)
        .expect("map should also have a planet beyond Recycler range");
    let owner = model.players[0].id;
    let planet = model.map.get_mut(planet_id);
    planet.owned = Some(owner);
    planet.controlled = Some(owner);
    planet.army.insert(Unit::Building(Building::Recycler), 2);
    let idle_planet = model.map.get_mut(idle_planet_id);
    idle_planet.owned = Some(owner);
    idle_planet.controlled = Some(owner);
    idle_planet.army.insert(Unit::Building(Building::Recycler), 2);

    let player = model.players[0].clone();
    let mut session = MultiplayerSession::default();
    session.active_game = Some(GameRecord {
        submitted_players: Vec::new(),
        id: GameId::new("recycler-animation"),
        code: GameCode::new("RECYCLE"),
        revision: 0,
        saved_at: 0,
        max_players: 2,
        status: model.status,
        persisted: PersistedGame::new(model.clone()),
        members: vec![],
    });
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<Time>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<WorldAssets>()
        .init_resource::<Missions>()
        .insert_resource(Settings {
            turn: model.turn as usize,
            ..default()
        })
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(session)
        .add_systems(Startup, draw_map)
        .add_systems(Update, animate_recyclers);
    let camera = app.world_mut().spawn((Camera2d, MainCamera)).id();
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    // The fade needs elapsed time, while the route assertions below intentionally start at zero.
    app.world_mut().insert_resource(Time::<()>::default());

    let (recyclers, scans, idle_recyclers, idle_scans) = {
        let world = app.world_mut();
        let mut recyclers = world
            .query::<(Entity, &RecyclerCmp)>()
            .iter(world)
            .filter(|(_, marker)| marker.planet == planet_id)
            .map(|(entity, marker)| (entity, marker.level, marker.phase))
            .collect::<Vec<_>>();
        recyclers.sort_by_key(|(_, level, _)| *level);
        let idle_recyclers = world
            .query::<(Entity, &RecyclerCmp)>()
            .iter(world)
            .filter(|(_, marker)| marker.planet == idle_planet_id)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        let scans = world
            .query::<(Entity, &RecyclerScanCmp)>()
            .iter(world)
            .filter(|(_, marker)| marker.planet == planet_id)
            .map(|(entity, marker)| (entity, marker.recycler_level))
            .collect::<Vec<_>>();
        let idle_scans = world
            .query::<(Entity, &RecyclerScanCmp)>()
            .iter(world)
            .filter(|(_, marker)| marker.planet == idle_planet_id)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        (recyclers, scans, idle_recyclers, idle_scans)
    };
    assert_eq!(recyclers.len(), Building::MAX_LEVEL);
    assert_eq!(
        recyclers.iter().map(|(_, level, _)| *level).collect::<Vec<_>>(),
        (1..=Building::MAX_LEVEL).collect::<Vec<_>>()
    );
    assert!(recyclers.windows(2).all(|pair| pair[0].2 != pair[1].2));
    for (_, level, phase) in &recyclers {
        assert_eq!(*phase, recycler_phase(planet_id, *level));
    }
    assert_eq!(scans.len(), Building::MAX_LEVEL * 3);
    assert_eq!(idle_recyclers.len(), Building::MAX_LEVEL);
    assert_eq!(idle_scans.len(), Building::MAX_LEVEL * 3);
    for (entity, _, _) in &recyclers {
        let transform = app.world().get::<Transform>(*entity).unwrap();
        let pickable = app.world().get::<Pickable>(*entity).unwrap();
        if app.world().get::<Visibility>(*entity) == Some(&Visibility::Inherited) {
            let world_depth = PLANET_Z + transform.translation.z;
            assert!(world_depth > ASTEROID_BELT_DEPTH);
            let radius = app.world().resource::<Map>().get(planet_id).size();
            if transform.translation.truncate().length() <= radius * 0.70 {
                assert!(world_depth > PLANET_Z, "docking craft must remain visible");
            } else if transform.translation.truncate().length() >= radius * 0.90 {
                assert!(world_depth < PLANET_Z);
            }
        }
        assert_eq!(*pickable, Pickable::IGNORE);
    }
    assert_eq!(
        recyclers
            .iter()
            .filter(|(entity, _, _)| {
                app.world().get::<Visibility>(*entity) == Some(&Visibility::Inherited)
            })
            .count(),
        2
    );
    assert!(idle_recyclers
        .iter()
        .all(|recycler| app.world().get::<Visibility>(*recycler) == Some(&Visibility::Hidden)));
    assert!(idle_scans
        .iter()
        .all(|scan| app.world().get::<Visibility>(*scan) == Some(&Visibility::Hidden)));

    // Put the first two workers into a fresh collection trip together: even then they visibly
    // split between two separate nearby rocks instead of stacking on one target.
    for (entity, _, _) in recyclers.iter().take(2) {
        app.world_mut().get_mut::<RecyclerCmp>(*entity).unwrap().phase = 4.4;
    }
    app.update();
    let first_scan = scans.iter().find(|(_, level)| *level == 1).unwrap().0;
    let second_scan = scans.iter().find(|(_, level)| *level == 2).unwrap().0;
    let first_target = app.world().get::<Transform>(first_scan).unwrap().translation.truncate();
    let second_target = app.world().get::<Transform>(second_scan).unwrap().translation.truncate();
    assert!(first_target.distance(second_target) > 1.0);

    let recycler = recyclers[0].0;
    let planet = app.world().resource::<Map>().get(planet_id);
    assert!(
        planet.position.distance(first_asteroid)
            > planet.size() * 0.5 + Planet::SIZE * RECYCLER_ASTEROID_MINIMUM_TRAVEL_AU
    );
    let rotating_targets = {
        let marker = app.world().get::<RecyclerCmp>(recycler).unwrap();
        (0..4)
            .map(|trip| {
                recycler_animation_target(
                    RecyclerSource::AsteroidField {
                        target: first_asteroid,
                    },
                    Some(&asteroid_targets),
                    marker,
                    planet,
                    trip,
                )
            })
            .collect::<Vec<_>>()
    };
    assert!(rotating_targets
        .iter()
        .enumerate()
        .all(|(index, target)| rotating_targets[..index].iter().all(|other| other != target)));
    let level_one_scans = scans
        .iter()
        .filter(|(_, level)| *level == 1)
        .map(|(entity, _)| *entity)
        .collect::<Vec<_>>();
    app.world_mut().get_mut::<RecyclerCmp>(recycler).unwrap().phase = 0.0;
    app.update();
    let next_asteroid_index = {
        let map = app.world().resource::<Map>();
        let placements =
            shared_asteroid_belt_placements(map, shared_asteroid_belt_layout(map).unwrap());
        let targets = recycler_asteroid_target_groups_at_elapsed(map, &placements, 0.0);
        let mut assignments = BTreeMap::new();
        assigned_recycler_asteroid_target(
            map,
            &placements,
            &mut assignments,
            Some(&targets[&planet_id]),
            app.world().get::<RecyclerCmp>(recycler).unwrap(),
            0,
            0.0,
        )
        .unwrap();
        assignments[&(planet_id, 1)].next_placement_index
    };

    app.world_mut()
        .resource_mut::<Time>()
        .advance_by(Duration::from_secs_f32(RECYCLER_CYCLE_SECONDS / 6.0));
    app.update();
    let outbound = app.world().get::<Transform>(recycler).unwrap().translation;
    assert!(outbound.truncate().length() > Planet::SIZE * 0.05);

    app.world_mut()
        .resource_mut::<Time>()
        .advance_by(Duration::from_secs_f32(RECYCLER_CYCLE_SECONDS / 6.0));
    app.update();
    assert!(level_one_scans
        .iter()
        .all(|scan| app.world().get::<Visibility>(*scan) == Some(&Visibility::Inherited)));
    assert!(level_one_scans.iter().all(|scan| app
        .world()
        .get::<Transform>(*scan)
        .unwrap()
        .scale
        .x
        > 5.0));
    let recycler_color = app.world().get::<Sprite>(recycler).unwrap().color.to_srgba();
    for scan in &level_one_scans {
        let handle = app.world().get::<MeshMaterial2d<ColorMaterial>>(*scan).unwrap();
        let scan_color = app
            .world()
            .resource::<Assets<ColorMaterial>>()
            .get(&handle.0)
            .unwrap()
            .color
            .to_srgba();
        assert!((scan_color.red - recycler_color.red).abs() < 1e-6);
        assert!((scan_color.green - recycler_color.green).abs() < 1e-6);
        assert!((scan_color.blue - recycler_color.blue).abs() < 1e-6);
    }

    let assigned_asteroid = |app: &App, scan: Entity| {
        let map = app.world().resource::<Map>();
        let layout = shared_asteroid_belt_layout(map).unwrap();
        let placements = shared_asteroid_belt_placements(map, layout);
        let elapsed = app.world().resource::<Time>().elapsed_secs();
        let scan_target = app.world().get::<Transform>(scan).unwrap().translation.truncate()
            + map.get(planet_id).position;
        placements
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| {
                asteroid_position_at_elapsed(map, left, elapsed)
                    .distance_squared(scan_target)
                    .total_cmp(
                        &asteroid_position_at_elapsed(map, right, elapsed)
                            .distance_squared(scan_target),
                    )
            })
            .unwrap()
            .0
    };
    let assignment_before = assigned_asteroid(&app, first_scan);
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    assert_eq!(assigned_asteroid(&app, first_scan), assignment_before);
    assert_eq!(app.world().get::<Visibility>(recycler), Some(&Visibility::Inherited));

    app.world_mut()
        .resource_mut::<Time>()
        .advance_by(Duration::from_secs_f32(RECYCLER_CYCLE_SECONDS * 2.0 / 3.0 - 1.0));
    app.update();
    let returned = app.world().get::<Transform>(recycler).unwrap().translation;
    let (expected_position, current_target) = {
        let map = app.world().resource::<Map>();
        let layout = shared_asteroid_belt_layout(map).unwrap();
        let placements = shared_asteroid_belt_placements(map, layout);
        let elapsed = app.world().resource::<Time>().elapsed_secs();
        let current_target =
            asteroid_position_at_elapsed(map, &placements[next_asteroid_index], elapsed);
        ((current_target - map.get(planet_id).position) * recycler_progress(0.0), current_target)
    };
    assert!(returned.truncate().distance(expected_position) < Planet::SIZE * 0.001);
    assert!(current_target.distance(first_asteroid) > 1.0);
    assert!(level_one_scans
        .iter()
        .all(|scan| app.world().get::<Visibility>(*scan) == Some(&Visibility::Hidden)));

    for level in 0..=Building::MAX_LEVEL {
        app.world_mut()
            .resource_mut::<Map>()
            .get_mut(planet_id)
            .army
            .insert(Unit::Building(Building::Recycler), level);
        app.update();
        let visible = recyclers
            .iter()
            .filter(|(entity, _, _)| {
                app.world().get::<Visibility>(*entity) == Some(&Visibility::Inherited)
            })
            .count();
        assert_eq!(visible, level, "one Recycler worker should appear per completed level");
    }

    if let Projection::Orthographic(projection) =
        &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
    {
        projection.scale = DEVELOPMENT_MAX_SCALE + 0.01;
    }
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    let faded_recyclers = recyclers
        .iter()
        .filter(|(entity, _, _)| {
            app.world().get::<Visibility>(*entity) == Some(&Visibility::Inherited)
        })
        .collect::<Vec<_>>();
    assert_eq!(faded_recyclers.len(), Building::MAX_LEVEL);
    assert!(faded_recyclers.iter().all(|(entity, _, _)| {
        let alpha = app.world().get::<Sprite>(*entity).unwrap().color.alpha();
        (0.4..0.5).contains(&alpha)
    }));

    if let Projection::Orthographic(projection) =
        &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
    {
        projection.scale = 1.06;
    }
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    assert!(recyclers
        .iter()
        .all(|(entity, _, _)| app.world().get::<Visibility>(*entity) == Some(&Visibility::Hidden)));
    assert!(scans
        .iter()
        .all(|(entity, _)| app.world().get::<Visibility>(*entity) == Some(&Visibility::Hidden)));

    let before_wrap = Quat::from_rotation_z(recycler_heading(Vec2::X, Vec2::Y, 0.9999));
    let after_wrap = Quat::from_rotation_z(recycler_heading(Vec2::Y, Vec2::NEG_X, 0.0001));
    assert!(before_wrap.angle_between(after_wrap) < 0.01);
    assert_eq!(recycler_progress(0.30), 1.0);
    assert_eq!(recycler_progress(0.6199), 1.0);
    assert!(
        (recycler_progress(RECYCLER_LANDING_CYCLE - 0.0001)
            - recycler_progress(RECYCLER_LANDING_CYCLE + 0.0001))
        .abs()
            < 0.001
    );
    assert!((recycler_progress(0.9999) - recycler_progress(0.0001)).abs() < 0.001);
}

#[test]
fn recycler_phase_offsets_keep_collection_turnarounds_on_separate_asteroids() {
    let planet = Planet::new(0, "Recycler".into(), Vec2::ZERO, false, 1.0);
    let targets = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];
    let recyclers = (1..=Building::MAX_LEVEL)
        .map(|level| RecyclerCmp {
            planet: planet.id,
            level,
            phase: recycler_phase(planet.id, level),
        })
        .collect::<Vec<_>>();

    assert!(recyclers.iter().any(|recycler| recycler.phase >= 1.0));
    for step in 0..1_000 {
        let elapsed_cycles = step as f32 / 1_000.0;
        let mut occupied = Vec::new();
        for recycler in &recyclers {
            let cycle_time = elapsed_cycles + recycler.phase;
            let cycle = cycle_time.fract();
            if (0.30..0.62).contains(&cycle) {
                occupied.push(recycler_animation_target(
                    RecyclerSource::AsteroidField {
                        target: targets[0],
                    },
                    Some(&targets),
                    recycler,
                    &planet,
                    cycle_time.floor() as u64,
                ));
            }
        }
        assert!(occupied
            .iter()
            .enumerate()
            .all(|(index, target)| occupied[..index].iter().all(|other| other != target)));
    }
}

#[test]
fn multiplayer_projection_repairs_an_empty_asteroid_field_without_duplicates() {
    let map = GameModel::new([29; 32], GameRules::default()).unwrap().map;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .insert_resource(map)
        .add_systems(Update, ensure_asteroid_belt);

    app.update();
    app.update();
    let initial_count = {
        let world = app.world_mut();
        assert_eq!(world.query_filtered::<Entity, With<AsteroidBeltCmp>>().iter(world).count(), 1);
        world.query_filtered::<Entity, With<AsteroidCmp>>().iter(world).count()
    };
    assert!(initial_count >= ASTEROID_BELT_MINIMUM_COUNT);

    let asteroids = {
        let world = app.world_mut();
        world.query_filtered::<Entity, With<AsteroidCmp>>().iter(world).collect::<Vec<_>>()
    };
    for entity in asteroids {
        app.world_mut().despawn(entity);
    }
    app.update();

    let world = app.world_mut();
    assert_eq!(world.query_filtered::<Entity, With<AsteroidBeltCmp>>().iter(world).count(), 1);
    assert_eq!(
        world.query_filtered::<Entity, With<AsteroidCmp>>().iter(world).count(),
        initial_count
    );
}

#[test]
fn every_supported_map_gets_one_seed_varied_asteroid_field_with_planet_clearance() {
    let rules = [
        GameRules {
            planets_per_player: 5,
            moons_percent: 0,
            player_count: 1,
            practice_mode: true,
            ..default()
        },
        GameRules::default(),
        GameRules {
            planets_per_player: 20,
            moons_percent: 100,
            player_count: 4,
            ..default()
        },
    ];
    let mut radii = Vec::new();
    for rules in rules {
        for seed in 0..32_u8 {
            let map = GameModel::new([seed; 32], rules.clone()).unwrap().map;
            let layout = asteroid_belt_layout(&map).unwrap();
            assert!((0..=1).contains(&layout.between_bands));
            assert!(layout.radius.is_finite() && layout.radius > 0.0);
            assert!((ASTEROID_BELT_MINIMUM_COUNT..=ASTEROID_BELT_MAXIMUM_COUNT)
                .contains(&asteroid_belt_asteroid_count(layout.radius)));
            let gap = solar_band_gaps(&map)
                .into_iter()
                .find(|gap| gap.between_bands == layout.between_bands)
                .unwrap();
            assert!(layout.radius - layout.radial_half_width > gap.inner_center);
            assert!(layout.radius + layout.radial_half_width < gap.outer_center);
            let star = map.solar_star_position();
            let planets = map.planets();
            let placements = asteroid_belt_placements(&map, layout);
            let base_count = asteroid_belt_asteroid_count(layout.radius);
            assert!((base_count * 3 / 4..=base_count).contains(&placements.len()));
            for placement in &placements {
                let position = star + Vec2::from_angle(placement.phase) * placement.radius;
                for planet in &planets {
                    assert!(
                        position.distance(planet.position)
                            > planet.size() * 0.5
                                + placement.diameter * 0.5
                                + ASTEROID_PLANET_CLEARANCE
                                - 2.0
                    );
                }
            }
            radii.push(layout.radius.to_bits());
        }
    }
    radii.sort_unstable();
    radii.dedup();
    assert!(radii.len() > 16);
}

#[test]
fn every_game_map_has_one_visible_belt_between_adjacent_solar_areas() {
    let mut minimum_visible = usize::MAX;
    let mut worst_case = None;
    for player_count in 1..=4 {
        for planets_per_player in [5, 10, 20] {
            for moons_percent in [0, 30, 100] {
                let rules = GameRules {
                    planets_per_player,
                    moons_percent,
                    player_count,
                    practice_mode: player_count == 1,
                    ..default()
                };
                for sample in 0..256_u64 {
                    let seed = DeterministicRngState::from_u64(
                        sample
                            + player_count as u64 * 17
                            + planets_per_player as u64 * 101
                            + moons_percent as u64 * 10_003,
                    )
                    .seed;
                    let map = GameModel::new(seed, rules.clone()).unwrap().map;
                    let layout = asteroid_belt_layout(&map).unwrap();
                    let gap = solar_band_gaps(&map)
                        .into_iter()
                        .find(|gap| gap.between_bands == layout.between_bands)
                        .unwrap();
                    assert!((0..=1).contains(&layout.between_bands));
                    assert!(layout.radius - layout.radial_half_width > gap.inner_center);
                    assert!(layout.radius + layout.radial_half_width < gap.outer_center);
                    let placements = asteroid_belt_placements(&map, layout);
                    let visible = visible_asteroid_count(&map, &placements);
                    if visible < minimum_visible {
                        minimum_visible = visible;
                        worst_case = Some((
                            player_count,
                            planets_per_player,
                            moons_percent,
                            sample,
                            layout.radius,
                            layout.between_bands,
                        ));
                    }
                }
            }
        }
    }
    assert!(
        minimum_visible >= ASTEROID_BELT_MINIMUM_VISIBLE_COUNT,
        "game has no recognizable asteroid belt inside the playable map: \
         minimum_visible={minimum_visible}, worst_case={worst_case:?}"
    );
}

#[test]
fn three_player_five_world_practice_keeps_the_belt_in_every_home_view() {
    let rules = GameRules {
        planets_per_player: 5,
        moons_percent: 30,
        player_count: 3,
        practice_mode: true,
        ..default()
    };
    let viewport_size = Vec2::new(1536.0, 888.0) * MAX_ZOOM;
    let mut minimum_visible = usize::MAX;
    for sample in 0..2048_u64 {
        let seed = DeterministicRngState::from_u64(sample).seed;
        let model = GameModel::new(seed, rules.clone()).unwrap();
        let layout = asteroid_belt_layout(&model.map).unwrap();
        let placements = asteroid_belt_placements(&model.map, layout);
        for player in &model.players {
            let view =
                Rect::from_center_size(model.map.get(player.home_planet).position, viewport_size);
            let visible = placements
                .iter()
                .filter(|placement| {
                    let margin = placement.diameter * ASTEROID_MAX_RENDER_SCALE * 0.5
                        + ASTEROID_MAXIMUM_WOBBLE;
                    let position = model.map.solar_star_position()
                        + Vec2::from_angle(placement.phase) * placement.radius;
                    position.x - margin >= view.min.x
                        && position.x + margin <= view.max.x
                        && position.y - margin >= view.min.y
                        && position.y + margin <= view.max.y
                })
                .count();
            minimum_visible = minimum_visible.min(visible);
        }
    }
    assert!(
        // A home view can crop the arc; about a dozen separated rocks keep it recognizable.
        minimum_visible >= 11,
        "a 3-player, 5-world practice home view can lose the asteroid belt: \
         minimum_visible={minimum_visible}"
    );
}

#[test]
fn celestial_landmarks_keep_their_opacity_and_leave_the_view_through_parallax() {
    for expected_kind in CelestialKind::ALL {
        let map = (0..64)
            .map(|seed| GameModel::new([seed; 32], GameRules::default()).unwrap().map)
            .find(|map| map_scenery_selection(map) == expected_kind)
            .unwrap();
        let anchor = celestial_position(&map, expected_kind).extend(FIRST_STAR_DEPTH);
        let camera_origin = anchor.truncate();
        let sun_anchor = solar_star_position(&map).extend(SOLAR_STAR_DEPTH);
        assert!(anchor.z > BACKGROUND_Z && anchor.z < VORONOI_Z);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .init_asset::<TextureAtlasLayout>()
            .init_asset::<AudioSource>()
            .init_resource::<WorldAssets>()
            .insert_resource(map)
            .add_systems(
                Startup,
                |mut commands: Commands, assets: Res<WorldAssets>, map: Res<Map>| {
                    spawn_ambient_stars(&mut commands);
                    spawn_background_landmarks(&mut commands, &assets, &map);
                },
            )
            .add_systems(Update, (animate_space_scenery, update_parallax));
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Transform::from_translation(camera_origin.extend(1.0)),
                Projection::Orthographic(OrthographicProjection {
                    scale: 1.0,
                    ..OrthographicProjection::default_2d()
                }),
            ))
            .id();
        app.update();

        let world = app.world_mut();
        assert_eq!(world.query::<&CelestialCmp>().iter(world).count(), 1);
        assert_eq!(world.query::<&SolarStarCmp>().iter(world).count(), 1);
        let kind = map_scenery_selection(world.resource::<Map>());
        let mut layers = world.query::<(&ParallaxCmp, &Children)>();
        let mut nebula_parallax = None;
        let mut celestial_follow = None;
        for (parallax, children) in layers.iter(world) {
            for child in children.iter() {
                if world.get::<NebulaCmp>(child).is_some() {
                    nebula_parallax = Some((parallax.camera_follow, parallax.zoom_power));
                }
                if world.get::<CelestialCmp>(child).is_some() {
                    celestial_follow = Some(parallax.camera_follow);
                }
            }
        }

        let mut celestial_frames = world.query::<(&CelestialFrameCmp, &Sprite)>();
        let frames = celestial_frames.iter(world).collect::<Vec<_>>();
        assert_eq!(frames.len(), 2);
        assert!(
            (frames.iter().map(|(_, sprite)| sprite.color.to_srgba().alpha).sum::<f32>()
                - kind.opacity())
            .abs()
                < 1e-5
        );
        for (frame, sprite) in frames {
            assert!(frame.slot < 2);
            assert_eq!(sprite.custom_size, Some(CELESTIAL_SIZE * kind.size_scale()));
            let color = sprite.color.to_srgba();
            assert!((color.red - CELESTIAL_TINT).abs() < f32::EPSILON);
            assert!((color.green - CELESTIAL_TINT).abs() < f32::EPSILON);
            assert!((color.blue - CELESTIAL_TINT).abs() < f32::EPSILON);
            assert!((0.0..=kind.opacity()).contains(&color.alpha));
        }

        assert_eq!(nebula_parallax, Some((NEBULA_PARALLAX_FOLLOW, NEBULA_ZOOM_POWER)));
        assert_eq!(celestial_follow, Some(CELESTIAL_PARALLAX_FOLLOW));
        let first_star_layer = world
            .query::<(Entity, &Transform, &Children)>()
            .iter(world)
            .filter(|(_, _, children)| {
                children.iter().any(|child| world.get::<AmbientStarCmp>(child).is_some())
            })
            .min_by(|(_, left, _), (_, right, _)| {
                left.translation.z.total_cmp(&right.translation.z)
            })
            .unwrap()
            .0;
        let celestial_layer =
            world.query_filtered::<&ChildOf, With<CelestialCmp>>().single(world).unwrap().parent();
        let mut landmarks = world.query::<(&CelestialCmp, &GlobalTransform)>();
        let (celestial, transform) = landmarks.single(world).unwrap();
        assert_eq!(celestial.kind, expected_kind);
        assert_eq!(celestial.frames.len(), kind.frame_count());
        assert!(transform.translation().distance(anchor) < 0.01);

        // A distant pan moves the landmark off screen without changing its opacity.
        let camera_position = (camera_origin + Vec2::new(-2_000.0, 700.0)).extend(1.0);
        world.get_mut::<Transform>(camera).unwrap().translation = camera_position;
        app.update();
        let world = app.world_mut();
        let pan_position = landmarks.single(world).unwrap().1.translation();
        let expected_pan = anchor
            + ((camera_position.truncate() - camera_origin) * CELESTIAL_PARALLAX_FOLLOW)
                .extend(0.0);
        assert!(pan_position.distance(expected_pan) < 0.01);
        let mut frame_sprites = world.query_filtered::<&Sprite, With<CelestialFrameCmp>>();
        let pan_alpha = frame_sprites.iter(world).map(|sprite| sprite.color.alpha()).sum::<f32>();
        assert!(pan_position.distance(anchor) > 10.0);
        assert!((pan_alpha - expected_kind.opacity()).abs() < 1e-5);
        assert!(
            (pan_position.x - camera_position.x).abs()
                > WIDTH * 0.5 + CELESTIAL_SIZE.x * expected_kind.size_scale() * 0.5
        );

        app.world_mut().get_mut::<Transform>(camera).unwrap().translation =
            camera_origin.extend(1.0);
        app.update();

        // Both cross-faded frames remain behind planets throughout the zoom range.
        let mut apparent_widths = Vec::new();
        let mut nebula_apparent_widths = Vec::new();
        for zoom in [MIN_ZOOM, 1.0, MAX_ZOOM] {
            if let Projection::Orthographic(projection) =
                &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
            {
                projection.scale = zoom;
            }
            app.update();
            let world = app.world_mut();
            assert_eq!(
                world.get::<Transform>(celestial_layer).unwrap().translation.z,
                world.get::<Transform>(first_star_layer).unwrap().translation.z,
            );
            let mut frames =
                world.query_filtered::<(&Sprite, &GlobalTransform), With<CelestialFrameCmp>>();
            for (sprite, transform) in frames.iter(world) {
                assert!(transform.translation().z > BACKGROUND_Z);
                assert!(transform.translation().z < VORONOI_Z);
                assert!(transform.translation().z < PLANET_Z);
                assert!(transform.translation().truncate().distance(anchor.truncate()) < 0.01);
                let scale = transform.to_scale_rotation_translation().0;
                apparent_widths.push(sprite.custom_size.unwrap().x * scale.x / zoom);
            }
            let mut nebula = world.query_filtered::<(&Sprite, &GlobalTransform), With<NebulaCmp>>();
            let (sprite, transform) = nebula.single(world).unwrap();
            let scale = transform.to_scale_rotation_translation().0;
            nebula_apparent_widths.push(sprite.custom_size.unwrap().x * scale.x / zoom);
        }
        let smallest = apparent_widths.iter().copied().fold(f32::INFINITY, f32::min);
        let largest = apparent_widths.iter().copied().fold(0.0, f32::max);
        let expected_ratio = MAX_ZOOM / MIN_ZOOM;
        assert!((largest / smallest - expected_ratio).abs() < 1e-3);
        assert!(largest > smallest);
        let smallest_nebula = nebula_apparent_widths.iter().copied().fold(f32::INFINITY, f32::min);
        let largest_nebula = nebula_apparent_widths.iter().copied().fold(0.0, f32::max);
        assert!((largest_nebula / smallest_nebula - 1.0).abs() < 1e-3);

        // Time alone does not move the landmark away from its chosen edge.
        let world = app.world_mut();
        let before_drift = *landmarks.single(world).unwrap().1;
        world
            .resource_mut::<Time<bevy::time::Virtual>>()
            .advance_by(std::time::Duration::from_secs(36_000));
        app.update();
        let world = app.world_mut();
        let transform = landmarks.single(world).unwrap().1;
        assert_eq!(transform, &before_drift);
        assert!(transform.translation().distance(anchor) < 0.01);
        let mut suns = world.query_filtered::<&GlobalTransform, With<SolarStarCmp>>();
        assert_eq!(suns.single(world).unwrap().translation(), sun_anchor);
        let mut sun_roots = world.query_filtered::<&Transform, With<SolarStarCmp>>();
        let expected_rotation = Quat::from_rotation_z(36_000.0 * SOLAR_STAR_ANGULAR_SPEED);
        assert!(sun_roots.single(world).unwrap().rotation.angle_between(expected_rotation) < 1e-4);
        let world = app.world_mut();
        let planet_position = world.resource::<Map>().planets[0].position;
        // Looking at a planet leaves every landmark behind the planet layer.
        for zoom in [MIN_ZOOM, 1.0, MAX_ZOOM] {
            let world = app.world_mut();
            world.get_mut::<Transform>(camera).unwrap().translation = planet_position.extend(1.0);
            if let Projection::Orthographic(projection) =
                &mut *world.get_mut::<Projection>(camera).unwrap()
            {
                projection.scale = zoom;
            }
            app.update();
            let world = app.world_mut();
            let mut landmark = world.query_filtered::<&Visibility, With<CelestialCmp>>();
            assert_eq!(*landmark.single(world).unwrap(), Visibility::Inherited);
            let mut frames = world.query_filtered::<&GlobalTransform, With<CelestialFrameCmp>>();
            for frame in frames.iter(world) {
                let expected = anchor.truncate()
                    + (planet_position - camera_origin) * CELESTIAL_PARALLAX_FOLLOW;
                assert!(frame.translation().truncate().distance(expected) < 0.01);
                assert!(frame.translation().z < PLANET_Z);
            }
        }
    }
}

#[test]
fn celestial_landmarks_stay_on_the_outer_edge_of_normal_small_and_offset_maps() {
    let generated =
        (0..64).map(|seed| GameModel::new([seed; 32], GameRules::default()).unwrap().map);
    let unusual = [
        Rect::new(1_000.0, -700.0, 4_200.0, 1_100.0),
        Rect::new(-50.0, -50.0, 50.0, 50.0),
        Rect::new(1_000.0, -700.0, 1_050.0, 900.0),
        Rect::new(-4_000.0, 2_000.0, 4_000.0, 2_040.0),
    ]
    .map(|rect| Map {
        rect,
        solar_corner: SolarCorner::BottomLeft,
        planets: Vec::new(),
    });
    for map in generated.chain(unusual) {
        for kind in CelestialKind::ALL {
            let size = CELESTIAL_SIZE * kind.size_scale();
            let position = celestial_position(&map, kind);
            let normalized = (position - map.rect.center()) / map.rect.half_size();
            assert!(normalized.x.abs() <= 1.0);
            assert!(normalized.y.abs() <= 1.0);
            assert!(normalized.x * map_scenery_corner(&map).x < 0.0);
            if map.rect.width() >= size.x + CELESTIAL_MAP_MARGIN * 2.0 {
                assert!(position.x - size.x * 0.5 >= map.rect.min.x + CELESTIAL_MAP_MARGIN - 1e-3);
                assert!(position.x + size.x * 0.5 <= map.rect.max.x - CELESTIAL_MAP_MARGIN + 1e-3);
                let edge_gap =
                    (position.x - map.rect.min.x).min(map.rect.max.x - position.x) - size.x * 0.5;
                assert!((edge_gap - CELESTIAL_MAP_MARGIN).abs() < 1e-3);
            }
            if map.rect.height() >= size.y + CELESTIAL_MAP_MARGIN * 2.0 {
                assert!(position.y - size.y * 0.5 >= map.rect.min.y - 1e-3);
                assert!(position.y + size.y * 0.5 <= map.rect.max.y + 1e-3);
            }
        }
    }
}

#[test]
fn compact_celestial_landmarks_start_at_a_map_corner() {
    for seed in 0..128 {
        let map = GameModel::new([seed; 32], GameRules::default()).unwrap().map;
        let kind = map_scenery_selection(&map);
        let position = celestial_position(&map, kind);
        if kind != CelestialKind::Magnetar {
            let size = CELESTIAL_SIZE * kind.size_scale();
            let vertical_inset = size.y * 0.5 + CELESTIAL_MAP_MARGIN;
            assert!(
                ((position.y - map.rect.center().y).abs()
                    - (map.rect.half_size().y - vertical_inset))
                    .abs()
                    < 1e-3
            );
        }
    }
}

#[test]
fn ambience_uses_three_star_depths_and_cross_shaped_glints() {
    let mut app = App::new();
    app.add_plugins(TransformPlugin).add_systems(Startup, |mut commands: Commands| {
        spawn_ambient_stars(&mut commands);
    });
    app.update();

    let world = app.world_mut();
    let mut layers = world.query::<(&ParallaxCmp, &Children)>();
    let mut star_layers = layers
        .iter(world)
        .filter(|(_, children)| {
            children.iter().any(|child| world.get::<AmbientStarCmp>(child).is_some())
        })
        .map(|(parallax, children)| {
            let star_count = children
                .iter()
                .filter(|child| world.get::<AmbientStarCmp>(*child).is_some())
                .count();
            (parallax.camera_follow, parallax.drift, star_count)
        })
        .collect::<Vec<_>>();
    star_layers.sort_by(|left, right| right.0.total_cmp(&left.0));
    assert_eq!(star_layers.len(), 3);
    assert_eq!(star_layers.iter().map(|layer| layer.2).collect::<Vec<_>>(), [525, 350, 275]);
    assert!(star_layers.windows(2).all(|layers| layers[0].0 > layers[1].0));
    assert!(star_layers.iter().any(|(_, drift, _)| drift.x < 0.0));
    assert!(star_layers.iter().any(|(_, drift, _)| drift.x > 0.0));

    let mut pulsars = world.query::<(&AmbientPulsarCmp, &Children)>();
    assert_eq!(pulsars.iter(world).count(), 18);
    assert!(pulsars.iter(world).all(|(_, children)| {
        children.len() == 2
            && children.iter().all(|child| world.get::<AmbientPulsarRayCmp>(child).is_some())
    }));
}

#[test]
fn comet_system_spawns_thin_half_screen_streaks_and_cleans_them_up() {
    let mut app = App::new();
    app.init_resource::<Time>()
        .insert_resource(AmbientCometSpawner {
            remaining: 0.0,
            sequence: 0,
        })
        .add_systems(Update, update_ambient_comets);
    app.world_mut().spawn((Camera2d, MainCamera));

    app.update();
    let world = app.world_mut();
    let mut comets =
        world.query_filtered::<(Entity, &Children, &AmbientCometCmp), With<AmbientCometCmp>>();
    let (comet, children, comet_data) = comets.single(world).unwrap();
    assert_eq!(children.len(), 2);
    let travel_distance = comet_data.velocity.length() * comet_data.lifetime;
    assert!((800.0 * 0.44..=800.0 * 0.56).contains(&travel_distance));
    assert!(comet_data.peak_alpha <= 0.54);
    let children = children.iter().collect::<Vec<_>>();
    assert!(children.iter().all(|child| world.get::<AmbientCometPartCmp>(*child).is_some()));
    assert!(children.iter().all(|child| {
        world
            .get::<Sprite>(*child)
            .and_then(|sprite| sprite.custom_size)
            .is_some_and(|size| size.x <= 200.0 && size.y <= 1.28)
    }));

    world.resource_mut::<Time>().advance_by(Duration::from_secs(5));
    app.update();
    assert!(app.world().get_entity(comet).is_err());
    assert!(children.iter().all(|child| app.world().get_entity(*child).is_err()));
}

#[test]
fn jump_gates_stay_clear_of_trading_posts_throughout_their_rotation() {
    let model = GameModel::new([17; 32], GameRules::default()).unwrap();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .insert_resource(model.players[0].clone())
        .insert_resource(model.map)
        .add_systems(Startup, draw_map);
    app.world_mut().spawn((Camera2d, MainCamera));
    app.update();

    let trading_posts = app
        .world_mut()
        .query::<(&TradingPostCmp, &Sprite, &RangeMarkerMotionCmp)>()
        .iter(app.world())
        .map(|(post, sprite, motion)| {
            (post.planet, (sprite.custom_size.unwrap(), motion.anchor, motion.phase))
        })
        .collect::<BTreeMap<_, _>>();
    assert!(!trading_posts.is_empty());
    let mut gates = app.world_mut().query::<(&JumpGateCmp, &Sprite, &Transform)>();
    assert_eq!(gates.iter(app.world()).count(), trading_posts.len());
    for (gate, sprite, transform) in gates.iter(app.world()) {
        let (trading_size, trading_anchor, trading_phase) = trading_posts[&gate.planet];
        // Circumscribed sprite bounds include every orientation of the spinning gate.
        let clearance = (sprite.custom_size.unwrap().length() + trading_size.length()) * 0.5;
        for step in 0..=240 {
            let elapsed = RANGE_MARKER_CYCLE_SECONDS * step as f32 / 240.0;
            let trading_position = range_marker_pose(trading_anchor, elapsed, trading_phase).0;
            assert!(
                transform.translation.truncate().distance(trading_position) > clearance,
                "the Jump Gate must stay clear of the Trading Post throughout its idle drift and full rotation"
            );
        }
    }
}

#[test]
fn adjacent_trading_post_reveals_its_marker_and_owner_territory_when_completed() {
    let mut model = GameModel::new(
        [31; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    model.players[1].color = PlayerColor::new(4).unwrap();
    let owner_color = model.players[1].color().color();
    model.map.get_mut(home).position = Vec2::X * Planet::SIZE * 1.5;
    let target = model.map.get_mut(enemy);
    target.position = Vec2::ZERO;
    target.controlled = Some(3);
    target.army.insert(Unit::Building(Building::JumpGate), 1);
    let mut session = MultiplayerSession::default();
    session.active_game = Some(GameRecord {
        submitted_players: Vec::new(),
        id: GameId::new("trading-post-visibility-test"),
        code: GameCode::new("ABCDEF"),
        revision: 0,
        saved_at: 1_700_000_000,
        max_players: 3,
        status: model.status,
        persisted: PersistedGame::new(model.clone()),
        members: vec![],
    });
    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<Missions>()
        .init_resource::<Settings>()
        .init_resource::<Assets<ColorMaterial>>()
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(session)
        .add_systems(Update, (update_planet_defenses, update_voronoi));
    app.world_mut().spawn((
        MainCamera,
        Projection::Orthographic(OrthographicProjection {
            scale: 0.5,
            ..OrthographicProjection::default_2d()
        }),
    ));
    let planet = app.world_mut().spawn(PlanetCmp::new(enemy)).id();
    let post = app
        .world_mut()
        .spawn((
            TradingPostCmp {
                planet: enemy,
            },
            Sprite::default(),
            Pickable::IGNORE,
        ))
        .id();
    let private_gate = app
        .world_mut()
        .spawn((
            JumpGateCmp {
                planet: enemy,
            },
            Sprite::default(),
            Pickable::IGNORE,
        ))
        .id();
    app.world_mut().entity_mut(planet).add_children(&[post, private_gate]);
    let mut territory = Vec::new();
    for is_border in [false, true] {
        let material = app.world_mut().resource_mut::<Assets<ColorMaterial>>().add(Color::WHITE);
        let mut entity = app.world_mut().spawn((
            Visibility::Hidden,
            MeshMaterial2d(material.clone()),
            TerritoryTransitionCmp::default(),
        ));
        if is_border {
            entity.insert(VoronoiEdgeCmp {
                planet: enemy,
                key: (0, 0, 1, 0),
            });
        } else {
            entity.insert(VoronoiCmp(enemy));
        }
        territory.push((
            entity.id(),
            material,
            if is_border {
                0.58
            } else {
                0.01
            },
        ));
    }
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(2));
    app.update();
    assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Hidden));
    for (entity, _, _) in &territory {
        assert_eq!(app.world().get::<Visibility>(*entity), Some(&Visibility::Hidden));
    }

    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(enemy)
        .army
        .insert(Unit::Building(Building::TradingPost), 1);
    app.update();
    assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Hidden));
    assert!(!app.world().get::<Pickable>(post).unwrap().is_hoverable);
    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(home)
        .army
        .insert(Unit::Building(Building::TradingPost), 1);
    app.update();
    assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Inherited));
    assert_eq!(app.world().get::<Sprite>(post).unwrap().color, owner_color);
    assert!(app.world().get::<Pickable>(post).unwrap().is_hoverable);
    assert!(can_open_trading_post(
        app.world().resource::<Map>(),
        app.world().resource::<Player>(),
        enemy,
    ));
    assert_eq!(app.world().get::<Visibility>(private_gate), Some(&Visibility::Hidden));
    app.update(); // Finish the normal territory color transition without advancing the game turn.
    for (entity, material, alpha) in &territory {
        assert_eq!(app.world().get::<Visibility>(*entity), Some(&Visibility::Inherited));
        assert_eq!(
            app.world().resource::<Assets<ColorMaterial>>().get(material).unwrap().color,
            owner_color.with_alpha(*alpha)
        );
    }

    let mut camera = app.world_mut().query_filtered::<&mut Projection, With<MainCamera>>();
    if let Projection::Orthographic(projection) = &mut *camera.single_mut(app.world_mut()).unwrap()
    {
        projection.scale = MAX_ZOOM;
    }
    app.update();
    assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Inherited));
    assert!(app.world().get::<Pickable>(post).unwrap().is_hoverable);

    app.world_mut().resource_mut::<Map>().get_mut(home).position = Vec2::X * Planet::SIZE * 3.01;
    app.update();
    app.update();
    assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Hidden));
    assert!(!app.world().get::<Pickable>(post).unwrap().is_hoverable);
    for (entity, _, _) in &territory {
        assert_eq!(app.world().get::<Visibility>(*entity), Some(&Visibility::Hidden));
    }
}

#[test]
fn trading_post_pointer_events_preview_both_owners_and_open_foreign_posts_with_one_way_range() {
    use bevy::camera::RenderTarget;
    use bevy::picking::{
        backend::HitData,
        pointer::{Location, PointerId},
    };
    use bevy::window::WindowRef;

    let mut model = GameModel::new([31; 32], GameRules::default()).unwrap();
    let home = model.players[0].home_planet;
    let enemy = model.players[1].home_planet;
    model.map.get_mut(home).position = Vec2::ZERO;
    model.map.get_mut(enemy).position = Vec2::X * Planet::SIZE * 3.5;
    for id in [home, enemy] {
        model.map.get_mut(id).army.insert(
            Unit::Building(Building::TradingPost),
            if id == home {
                3
            } else {
                1
            },
        );
    }
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<Missions>()
        .init_resource::<MultiplayerSession>()
        .insert_resource(model.players[0].clone())
        .insert_resource(model.map)
        .add_systems(Startup, draw_map)
        .add_systems(Update, update_planet_defenses);
    let window = app.world_mut().spawn(Window::default()).id();
    let camera = app
        .world_mut()
        .spawn((
            Camera2d,
            MainCamera,
            Projection::Orthographic(OrthographicProjection {
                scale: 0.5,
                ..OrthographicProjection::default_2d()
            }),
        ))
        .id();
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(2));
    app.update();
    let posts = app
        .world_mut()
        .query::<(Entity, &TradingPostCmp)>()
        .iter(app.world())
        .map(|(entity, post)| (post.planet, entity))
        .collect::<BTreeMap<_, _>>();
    let location = Location {
        target: RenderTarget::Window(WindowRef::Entity(window)).normalize(Some(window)).unwrap(),
        position: Vec2::ZERO,
    };
    let hit = HitData::new(camera, 0.0, None, None);
    for (planet, button, has_own_post, expected_open) in [
        (home, PointerButton::Primary, true, Some(home)),
        (enemy, PointerButton::Secondary, true, None),
        (enemy, PointerButton::Primary, true, Some(enemy)),
        (enemy, PointerButton::Primary, false, None),
    ] {
        if !has_own_post {
            app.world_mut()
                .resource_mut::<Map>()
                .get_mut(home)
                .army
                .remove(&Unit::Building(Building::TradingPost));
        }
        app.insert_resource(UiState {
            planet_selected: Some(home),
            ..default()
        });
        app.update();
        let post = posts[&planet];
        if !has_own_post && planet == enemy {
            assert!(!app.world().get::<Pickable>(post).unwrap().is_hoverable);
            assert_eq!(app.world().get::<Visibility>(post), Some(&Visibility::Hidden));
            continue;
        }
        assert!(app.world().get::<Pickable>(post).unwrap().is_hoverable);
        app.world_mut().trigger(Pointer::new(
            PointerId::Mouse,
            location.clone(),
            Over {
                hit: hit.clone(),
            },
            post,
        ));
        app.world_mut().flush();
        assert_eq!(
            app.world().resource::<UiState>().range_preview,
            Some(MapRangePreview::TradingPost(planet))
        );
        assert_eq!(
            app.world().get::<CursorIcon>(window),
            Some(&CursorIcon::from(SystemCursorIcon::Pointer))
        );
        app.world_mut().trigger(Pointer::new(
            PointerId::Mouse,
            location.clone(),
            Click {
                button,
                hit: hit.clone(),
                duration: Duration::from_millis(50),
                count: 1,
            },
            post,
        ));
        assert_eq!(app.world().resource::<UiState>().trading_post_open, expected_open);
        assert_eq!(
            app.world().resource::<UiState>().planet_selected,
            if expected_open.is_some() {
                None
            } else {
                Some(home)
            }
        );
        app.world_mut().trigger(Pointer::new(
            PointerId::Mouse,
            location.clone(),
            Out {
                hit: hit.clone(),
            },
            post,
        ));
        app.world_mut().flush();
        assert_eq!(app.world().resource::<UiState>().range_preview, None);
        assert_eq!(
            app.world().get::<CursorIcon>(window),
            Some(&CursorIcon::from(SystemCursorIcon::Default))
        );
    }

    app.world_mut().resource_mut::<Map>().get_mut(enemy).position = Vec2::X * Planet::SIZE * 4.01;
    app.insert_resource(UiState::default());
    app.update();
    assert!(!app.world().get::<Pickable>(posts[&enemy]).unwrap().is_hoverable);
    assert!(!can_open_trading_post(
        app.world().resource::<Map>(),
        app.world().resource::<Player>(),
        enemy
    ));
}

#[test]
fn conquered_orbitals_stay_gray_until_colonized() {
    let mut model = GameModel::new([17; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let enemy_home = model.players[1].home_planet;
    model.map.get_mut(enemy_home).army = Unit::orbitals()
        .into_iter()
        .map(|unit| (unit, Building::MAX_LEVEL))
        .collect::<Army>()
        .into();
    let session = MultiplayerSession::default();
    let own_color = session.player_color(player.id).color();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy_kira_audio::AudioSource>()
        .init_resource::<Time>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<WorldAssets>()
        .init_resource::<Missions>()
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(session)
        .add_systems(Startup, draw_map)
        .add_systems(Update, update_planet_defenses);
    app.world_mut().spawn((Camera2d, MainCamera));
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    let enemy = test_defenses(app.world_mut(), enemy_home);
    let enemy_railgun = test_railgun(app.world_mut(), enemy_home);
    let enemy_satellites = test_satellites(app.world_mut(), enemy_home);
    let enemy_phalanxes = test_phalanxes(app.world_mut(), enemy_home);
    // Actual conquest clears ownership: all surviving orbitals remain visible in neutral gray.
    {
        let mut map = app.world_mut().resource_mut::<Map>();
        let planet = map.get_mut(enemy_home);
        planet.control(1);
        planet.army.insert(Unit::Building(Building::TradingPost), 1);
    }
    let post = app
        .world_mut()
        .query::<(Entity, &TradingPostCmp)>()
        .iter(app.world())
        .find(|(_, marker)| marker.planet == enemy_home)
        .unwrap()
        .0;
    let orbitals = [enemy.1, enemy.2, enemy.4, enemy_railgun, post]
        .into_iter()
        .chain(enemy_satellites.iter().copied())
        .chain(enemy_phalanxes.iter().copied())
        .collect::<Vec<_>>();
    for colonized in [false, true] {
        if colonized {
            app.world_mut().resource_mut::<Map>().get_mut(enemy_home).colonize(1);
        }
        app.update();
        let expected = if colonized {
            own_color
        } else {
            Color::srgb_u8(190, 198, 210)
        };
        for entity in &orbitals {
            assert_eq!(app.world().get::<Visibility>(*entity), Some(&Visibility::Inherited));
            let actual = app.world().get::<Sprite>(*entity).unwrap().color;
            assert_eq!(actual.with_alpha(1.0), expected);
        }
        if !colonized {
            assert_eq!(app.world().get::<Pickable>(post), Some(&Pickable::IGNORE));
        }
    }
}

#[test]
fn infrastructure_uses_known_controllers_but_strategic_orbitals_are_public() {
    let mut model = GameModel::new(
        [17; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let own_home = model.players[0].home_planet;
    let enemy_home = model.players[1].home_planet;
    let unknown_home = model.players[2].home_planet;
    let army = Army::from([
        (Unit::planetary_shield(), 1),
        (Unit::space_dock(), 1),
        (Unit::Building(Building::OrbitalRailgun), 1),
        (Unit::Building(Building::SolarSatellite), Building::MAX_LEVEL),
        (Unit::Building(Building::CommandRelay), 1),
        (Unit::Building(Building::SensorPhalanx), 1),
        (Unit::Building(Building::JumpGate), 1),
    ]);
    for home in [own_home, enemy_home, unknown_home] {
        model.map.get_mut(home).army = army.clone().into();
    }
    let mut player = model.players[0].clone();
    player.reports.push(MissionReport {
        id: 1,
        turn: 1,
        scout_probes: 1_000_000,
        surviving_defender: army.into(),
        destination_owned: Some(2),
        destination_controlled: Some(2),
        ..empty_report(
            Mission {
                id: 1,
                owner: player.id,
                origin: own_home,
                destination: enemy_home,
                objective: Icon::Spy,
                ..default()
            },
            model.map.get(enemy_home).clone(),
        )
    });
    let mut session = MultiplayerSession::default();
    session.active_game = Some(GameRecord {
        submitted_players: Vec::new(),
        id: GameId::new("defense-color-test"),
        code: GameCode::new("ABCDEF"),
        revision: 0,
        saved_at: 1_700_000_000,
        max_players: 3,
        status: model.status,
        persisted: PersistedGame::new(model.clone()),
        members: vec![],
    });
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy_kira_audio::AudioSource>()
        .init_resource::<Time>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<WorldAssets>()
        .init_resource::<Missions>()
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(session)
        .add_plugins(bevy_tweening::TweeningPlugin)
        .add_systems(Startup, draw_map)
        .add_systems(
            Update,
            (
                update_planet_defenses.before(bevy_tweening::AnimationSystem::AnimationUpdate),
                animate_orbital_railguns.after(update_planet_defenses),
                animate_phalanx_drones,
            ),
        );
    let normal_shield_image = app.world_mut().resource_mut::<Assets<Image>>().add(Image::default());
    {
        let mut assets = app.world_mut().resource_mut::<WorldAssets>();
        assets.images.insert("planetary shield marker".into(), normal_shield_image.clone());
    }
    app.world_mut().spawn((Camera2d, MainCamera));
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(220));
    app.update();
    let own = test_defenses(app.world_mut(), own_home);
    let enemy = test_defenses(app.world_mut(), enemy_home);
    let unknown = test_defenses(app.world_mut(), unknown_home);
    let own_railgun = test_railgun(app.world_mut(), own_home);
    let enemy_railgun = test_railgun(app.world_mut(), enemy_home);
    let unknown_railgun = test_railgun(app.world_mut(), unknown_home);
    let own_satellites = test_satellites(app.world_mut(), own_home);
    let enemy_satellites = test_satellites(app.world_mut(), enemy_home);
    let unknown_satellites = test_satellites(app.world_mut(), unknown_home);
    let own_phalanxes = test_phalanxes(app.world_mut(), own_home);
    let enemy_phalanxes = test_phalanxes(app.world_mut(), enemy_home);
    let unknown_phalanxes = test_phalanxes(app.world_mut(), unknown_home);
    for drones in [&own_phalanxes, &enemy_phalanxes, &unknown_phalanxes] {
        assert_eq!(drones.len(), PHALANX_DRONE_COUNT);
        assert_eq!(
            drones
                .iter()
                .map(|entity| app.world().get::<SensorPhalanxCmp>(*entity).unwrap().index)
                .collect::<Vec<_>>(),
            (0..PHALANX_DRONE_COUNT).collect::<Vec<_>>()
        );
    }
    for satellites in [&own_satellites, &enemy_satellites, &unknown_satellites] {
        assert_eq!(satellites.len(), Building::MAX_LEVEL);
        assert_eq!(
            satellites
                .iter()
                .map(|entity| app.world().get::<SolarSatelliteCmp>(*entity).unwrap().level)
                .collect::<Vec<_>>(),
            (1..=Building::MAX_LEVEL).collect::<Vec<_>>()
        );
    }
    let shield_depth = app.world().get::<Transform>(own.0).unwrap().translation.z;
    let dock_depth = app.world().get::<Transform>(own.1).unwrap().translation.z;
    let railgun_depth = app.world().get::<Transform>(own_railgun).unwrap().translation.z;
    let gate_depth = app.world().get::<Transform>(own.2).unwrap().translation.z;
    let relay_depth = app.world().get::<Transform>(own.4).unwrap().translation.z;
    let phalanx_depths = own_phalanxes
        .iter()
        .map(|entity| app.world().get::<Transform>(*entity).unwrap().translation.z)
        .collect::<Vec<_>>();
    let satellite_depths = own_satellites
        .iter()
        .map(|entity| app.world().get::<Transform>(*entity).unwrap().translation.z)
        .collect::<Vec<_>>();
    assert!(
        MISSION_Z - 0.1 > PLANET_Z + dock_depth,
        "missions and their exhaust render above the orbital stack"
    );
    assert!(dock_depth > gate_depth);
    assert!(dock_depth > railgun_depth && railgun_depth > phalanx_depths[0]);
    assert!(dock_depth > relay_depth);
    assert!(phalanx_depths.iter().all(|&depth| dock_depth > depth));
    assert!(satellite_depths.iter().all(|&depth| gate_depth > depth && relay_depth > depth));
    assert!(phalanx_depths
        .iter()
        .all(|&phalanx| satellite_depths.iter().all(|&satellite| phalanx > satellite)));
    assert!(satellite_depths.iter().all(|&depth| depth > shield_depth));
    for level in 0..=Building::MAX_LEVEL {
        app.world_mut()
            .resource_mut::<Map>()
            .get_mut(own_home)
            .army
            .insert(Unit::Building(Building::SolarSatellite), level);
        app.update();
        let visible = own_satellites
            .iter()
            .filter(|entity| {
                *app.world().get::<Visibility>(**entity).unwrap() == Visibility::Inherited
            })
            .count();
        assert_eq!(visible, level, "one satellite should appear for each completed level");
    }

    // The dock and satellite network keep independent, seamless orbits.
    for (entity, radius, size, period) in [
        (own.1, Planet::SIZE * 0.75, Planet::SIZE * 0.4, Duration::from_secs(12)),
        (own.3, Planet::SIZE * 0.68, Planet::SIZE * 0.2, Duration::from_secs(14)),
    ] {
        let transform = app.world().get::<Transform>(entity).unwrap();
        let sprite = app.world().get::<Sprite>(entity).unwrap();
        let cycle = app.world().get::<TweenAnim>(entity).unwrap().tweenable().cycle_duration();
        assert!((transform.translation.truncate().length() - radius).abs() < 0.01);
        assert_eq!(sprite.custom_size, Some(Vec2::splat(size)));
        assert_eq!(cycle, period);
        assert_eq!(*app.world().get::<Pickable>(entity).unwrap(), Pickable::IGNORE);
    }
    for satellites in [&own_satellites, &enemy_satellites] {
        for entity in satellites {
            let transform = app.world().get::<Transform>(*entity).unwrap();
            assert!((transform.translation.truncate().length() - Planet::SIZE * 0.68).abs() < 0.01);
            assert_eq!(transform.rotation, Quat::IDENTITY);
            assert_eq!(
                app.world().get::<Sprite>(*entity).unwrap().custom_size,
                Some(Vec2::splat(Planet::SIZE * 0.2))
            );
            assert_eq!(*app.world().get::<Visibility>(*entity).unwrap(), Visibility::Inherited);
        }
    }
    assert_eq!(
        app.world().get::<Sprite>(own.0).unwrap().custom_size,
        Some(Vec2::splat(Planet::SIZE * 1.3))
    );
    assert_eq!(
        app.world().get::<TweenAnim>(own.0).unwrap().tweenable().cycle_duration(),
        Duration::from_secs(3)
    );
    assert_eq!(app.world().get::<TweenAnim>(own.0).unwrap().speed, 1.0);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().image, normal_shield_image);
    assert_eq!(app.world().get::<Transform>(own.0).unwrap().rotation, Quat::IDENTITY);
    let alpha_before_overload = app.world().get::<Sprite>(own.0).unwrap().color.alpha();
    app.world_mut().resource_mut::<Map>().get_mut(own_home).shield_overload =
        ShieldOverloadState::Overloaded;
    app.world_mut().resource_mut::<Map>().get_mut(enemy_home).shield_overload =
        ShieldOverloadState::Overloaded;
    app.world_mut().resource_mut::<Time>().advance_by(Duration::ZERO);
    app.update();
    assert!(app.world().get::<PlanetaryShieldCmp>(own.0).unwrap().overloaded);
    assert!(alpha_before_overload < PLANETARY_SHIELD_MAX_ALPHA);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().color.alpha(), PLANETARY_SHIELD_MAX_ALPHA);
    assert_eq!(app.world().get::<TweenAnim>(own.0).unwrap().speed, 0.0);
    assert_eq!(app.world().get::<Transform>(own.0).unwrap().rotation, Quat::IDENTITY);

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(325));
    app.update();
    let shield = app.world().get::<PlanetaryShieldCmp>(own.0).unwrap();
    assert!((shield.spin_factor - 0.5).abs() < 0.001);
    assert_eq!(
        app.world().get::<Sprite>(own.0).unwrap().color.alpha(),
        PLANETARY_SHIELD_MAX_ALPHA,
        "an overloaded shield must remain steadily visible"
    );
    let rotation_while_accelerating = app.world().get::<Transform>(own.0).unwrap().rotation;
    assert_ne!(rotation_while_accelerating, Quat::IDENTITY);

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(325));
    app.update();
    let shield = app.world().get::<PlanetaryShieldCmp>(own.0).unwrap();
    assert_eq!(shield.spin_factor, 1.0);
    assert_ne!(app.world().get::<Transform>(own.0).unwrap().rotation, rotation_while_accelerating);
    assert_eq!(
        app.world().get::<TweenAnim>(own.0).unwrap().tweenable().cycle_duration(),
        Duration::from_secs(3)
    );
    assert_eq!(app.world().get::<TweenAnim>(own.0).unwrap().speed, 0.0);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().color.alpha(), PLANETARY_SHIELD_MAX_ALPHA);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().image, normal_shield_image);
    assert!(
        !app.world().get::<PlanetaryShieldCmp>(enemy.0).unwrap().overloaded,
        "enemy overload intent must not leak through the map"
    );
    assert_eq!(app.world().get::<Sprite>(enemy.0).unwrap().image, normal_shield_image);
    assert_eq!(app.world().get::<Transform>(enemy.0).unwrap().rotation, Quat::IDENTITY);

    let rotation_before_stop = app.world().get::<Transform>(own.0).unwrap().rotation;
    app.world_mut().resource_mut::<Map>().get_mut(own_home).shield_overload =
        ShieldOverloadState::Ready;
    app.world_mut().resource_mut::<Map>().get_mut(enemy_home).shield_overload =
        ShieldOverloadState::Ready;
    app.world_mut().resource_mut::<Time>().advance_by(Duration::ZERO);
    app.update();
    assert!(!app.world().get::<PlanetaryShieldCmp>(own.0).unwrap().overloaded);
    assert_eq!(app.world().get::<PlanetaryShieldCmp>(own.0).unwrap().spin_factor, 1.0);
    assert_eq!(app.world().get::<TweenAnim>(own.0).unwrap().speed, 1.0);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().color.alpha(), PLANETARY_SHIELD_MAX_ALPHA);

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(325));
    app.update();
    let shield = app.world().get::<PlanetaryShieldCmp>(own.0).unwrap();
    assert!((shield.spin_factor - 0.5).abs() < 0.001);
    assert!(app.world().get::<Sprite>(own.0).unwrap().color.alpha() < PLANETARY_SHIELD_MAX_ALPHA);
    let rotation_after_slowing = app.world().get::<Transform>(own.0).unwrap().rotation;
    let slowing_rotation = rotation_before_stop.angle_between(rotation_after_slowing);
    assert!(slowing_rotation > 0.0);
    assert!(
        slowing_rotation < TAU * 0.325 / PLANETARY_SHIELD_OVERLOAD_ROTATION_SECONDS,
        "the ring decelerates instead of stopping abruptly"
    );

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(325));
    app.update();
    let stopped_rotation = app.world().get::<Transform>(own.0).unwrap().rotation;
    assert_eq!(app.world().get::<PlanetaryShieldCmp>(own.0).unwrap().spin_factor, 0.0);
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    assert_eq!(app.world().get::<Transform>(own.0).unwrap().rotation, stopped_rotation);
    assert_eq!(
        app.world().get::<TweenAnim>(own.0).unwrap().tweenable().cycle_duration(),
        Duration::from_secs(3)
    );
    assert_eq!(app.world().get::<TweenAnim>(own.0).unwrap().speed, 1.0);
    assert_eq!(app.world().get::<Sprite>(own.0).unwrap().image, normal_shield_image);
    let gate_anchor = app.world().get::<Transform>(own.2).unwrap().translation;
    let gate_rotation = app.world().get::<Transform>(own.2).unwrap().rotation;
    assert!((gate_anchor.truncate().length() - Planet::SIZE * 0.9).abs() < 0.01);
    assert_eq!(
        app.world().get::<Sprite>(own.2).unwrap().custom_size,
        Some(Vec2::splat(Planet::SIZE * 0.36))
    );
    assert_eq!(
        app.world().get::<TweenAnim>(own.2).unwrap().tweenable().cycle_duration(),
        Duration::from_secs(17)
    );
    assert_eq!(
        *app.world().get::<Pickable>(own.2).unwrap(),
        Pickable::IGNORE,
        "a lone owned gate must not receive hover, cursor, or click events"
    );
    let relay = app.world().get::<RangeMarkerMotionCmp>(own.4).unwrap();
    assert!((relay.anchor.length() - Planet::SIZE * 0.83).abs() < 0.01);
    assert!(
        app.world().get::<Transform>(own.4).unwrap().translation.truncate().distance(relay.anchor)
            <= 2.7
    );
    assert_eq!(
        app.world().get::<Sprite>(own.4).unwrap().custom_size,
        Some(Vec2::splat(Planet::SIZE * 0.34))
    );
    assert!(app.world().get::<TweenAnim>(own.4).is_none());
    assert_eq!(*app.world().get::<Pickable>(own.4).unwrap(), Pickable::IGNORE);

    for entity in &own_phalanxes {
        let drone = app.world().get::<SensorPhalanxCmp>(*entity).unwrap();
        assert!((drone.anchor.length() - Planet::SIZE * 0.83).abs() < 0.01);
        assert_eq!(
            app.world().get::<Sprite>(*entity).unwrap().custom_size,
            Some(Vec2::splat(Planet::SIZE * 0.23))
        );
        assert!(app.world().get::<TweenAnim>(*entity).is_none());
        assert!(app.world().get::<RangeMarkerMotionCmp>(*entity).is_none());
        assert_eq!(*app.world().get::<Pickable>(*entity).unwrap(), Pickable::default());
        assert!(
            app.world().get::<Transform>(*entity).unwrap().translation.distance(gate_anchor)
                > Planet::SIZE * (0.36 + 0.23) * 0.5,
            "the Phalanx formation must stay clear of the Jump Gate"
        );
    }
    let phalanx_transform = *app.world().get::<Transform>(own.5).unwrap();
    let railgun_transform = *app.world().get::<Transform>(own_railgun).unwrap();
    let railgun = app.world().get::<OrbitalRailgunCmp>(own_railgun).unwrap();
    assert!((railgun.anchor.length() - Planet::SIZE * ORBITAL_RAILGUN_RADIUS).abs() < 0.01);
    assert!(railgun.anchor.x.abs() < 0.01 && railgun.anchor.y > 0.0);
    let railgun_inner_edge =
        railgun.anchor.length() - Planet::SIZE * 0.48 * 0.5 - Vec2::new(1.1, 2.4).length();
    assert!(
        railgun_inner_edge > Planet::SIZE * 0.5,
        "the closer Railgun station must remain outside the planet throughout its idle drift"
    );
    for step in 0..=240 {
        let elapsed = RANGE_MARKER_CYCLE_SECONDS * step as f32 / 240.0;
        let railgun_position = range_marker_pose(railgun.anchor, elapsed, railgun.phase).0;
        for drone in &own_phalanxes {
            let drone = app.world().get::<SensorPhalanxCmp>(*drone).unwrap();
            let drone_pose = phalanx_drone_pose(drone, elapsed);
            let clearance = Planet::SIZE * (0.48 * 0.5 + 0.23 * 0.5 * 1.04);
            assert!(
                railgun_position.distance(drone_pose.translation.truncate()) > clearance,
                "the Railgun station must stay clear of every Phalanx drone over a full cycle"
            );
        }
    }
    assert!(app.world().get::<Children>(own_railgun).is_none());
    let satellite_position = app.world().get::<Transform>(own.3).unwrap().translation;
    let satellite_rotation = app.world().get::<Transform>(own.3).unwrap().rotation;
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(250));
    app.update();
    assert!(
        app.world()
            .get::<Transform>(own.5)
            .unwrap()
            .translation
            .distance(phalanx_transform.translation)
            > 0.01,
        "the Phalanx drones should move around one another"
    );
    let moved_railgun = app.world().get::<Transform>(own_railgun).unwrap();
    assert!(
        moved_railgun.translation.distance(railgun_transform.translation) > 0.01,
        "the Railgun should drift while holding station"
    );
    assert_eq!(moved_railgun.scale, Vec3::ONE, "the Railgun should not pulse in size");
    let satellite_transform = app.world().get::<Transform>(own.3).unwrap();
    assert!(satellite_transform.translation.distance(satellite_position) > 0.01);
    assert_eq!(
        satellite_transform.rotation, satellite_rotation,
        "satellites should orbit without spinning around themselves"
    );

    // An unseen control change remains private for ordinary infrastructure, while public
    // strategic orbitals continue to identify the planet's owner.
    // Use close zoom so these color assertions also expect fully opaque detail markers.
    for mut projection in app
        .world_mut()
        .query_filtered::<&mut Projection, With<MainCamera>>()
        .iter_mut(app.world_mut())
    {
        if let Projection::Orthographic(projection) = &mut *projection {
            projection.scale = 0.7;
        }
    }
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    app.world_mut().resource_mut::<Map>().get_mut(enemy_home).controlled = Some(3);
    for (index, color) in PLAYER_COLOR_PALETTE.into_iter().enumerate() {
        let enemy_color = PLAYER_COLOR_PALETTE[(index + 2) % PLAYER_COLOR_PALETTE.len()];
        {
            let mut session = app.world_mut().resource_mut::<MultiplayerSession>();
            let model = &mut session.active_game.as_mut().unwrap().persisted.state;
            model.player_mut(1).unwrap().color = color;
            model.player_mut(2).unwrap().color = enemy_color;
        }
        app.update();
        for ((shield, _, gate, satellite, relay, phalanx), expected) in
            [(&own, color), (&enemy, enemy_color)]
        {
            assert_eq!(*app.world().get::<Visibility>(*shield).unwrap(), Visibility::Inherited);
            for orbital in [gate, satellite, relay, phalanx] {
                assert_eq!(
                    *app.world().get::<Visibility>(*orbital).unwrap(),
                    Visibility::Inherited
                );
                assert_eq!(app.world().get::<Sprite>(*orbital).unwrap().color, expected.color());
            }
            let mut alphas = Vec::new();
            // Step across loop boundaries at a frame interval that does not divide the period.
            // Check the rendered sprite too: hue and alpha are presentation behavior.
            for _ in 0..354 {
                app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(17));
                app.update();
                let actual = app.world().get::<Sprite>(*shield).unwrap().color;
                assert!(actual
                    .with_alpha(1.)
                    .to_srgba()
                    .to_vec4()
                    .abs_diff_eq(expected.color().to_srgba().to_vec4(), 1e-6));
                alphas.push(actual.alpha());
            }
            for cycle in alphas.as_chunks::<177>().0 {
                assert!(cycle.iter().any(|&alpha| alpha < 0.01), "shield fades fully out");
                assert!(cycle.iter().any(|&alpha| alpha > 0.8), "shield becomes visible again");
            }
            for pair in alphas.windows(2) {
                let change = (pair[1] - pair[0]).abs();
                assert!(change < 0.02, "shield must not pop between frames: {pair:?}");
                if pair[0] < 0.001 || pair[0] > 0.849 {
                    assert!(change < 0.002, "shield must gently reverse its fade: {pair:?}");
                }
            }
        }
        let public_owner_color =
            app.world().resource::<MultiplayerSession>().player_color(2).color();
        for (dock, expected) in [(&own.1, color.color()), (&enemy.1, public_owner_color)] {
            assert_eq!(*app.world().get::<Visibility>(*dock).unwrap(), Visibility::Inherited);
            assert_eq!(app.world().get::<Sprite>(*dock).unwrap().color, expected);
        }
        for (railgun, expected) in
            [(&own_railgun, color.color()), (&enemy_railgun, public_owner_color)]
        {
            assert_eq!(*app.world().get::<Visibility>(*railgun).unwrap(), Visibility::Inherited);
            assert_eq!(app.world().get::<Sprite>(*railgun).unwrap().color, expected);
            assert_eq!(*app.world().get::<Pickable>(*railgun).unwrap(), Pickable::default());
        }
        for (satellites, expected) in [(&own_satellites, color), (&enemy_satellites, enemy_color)] {
            for satellite in satellites {
                assert_eq!(
                    *app.world().get::<Visibility>(*satellite).unwrap(),
                    Visibility::Inherited
                );
                assert_eq!(app.world().get::<Sprite>(*satellite).unwrap().color, expected.color());
            }
        }
        for (drones, expected) in [(&own_phalanxes, color), (&enemy_phalanxes, enemy_color)] {
            for drone in drones {
                assert_eq!(*app.world().get::<Visibility>(*drone).unwrap(), Visibility::Inherited);
                assert_eq!(app.world().get::<Sprite>(*drone).unwrap().color, expected.color());
                assert_eq!(*app.world().get::<Pickable>(*drone).unwrap(), Pickable::default());
            }
        }
        assert_eq!(
            *app.world().get::<Visibility>(unknown.1).unwrap(),
            Visibility::Inherited,
            "a Space Dock remains visible on a planet with no scan intelligence"
        );
        let unknown_owner_color =
            app.world().resource::<MultiplayerSession>().player_color(3).color();
        assert_eq!(app.world().get::<Sprite>(unknown.1).unwrap().color, unknown_owner_color);
        assert_eq!(
            *app.world().get::<Visibility>(unknown_railgun).unwrap(),
            Visibility::Inherited,
            "an Orbital Railgun remains visible on a planet with no scan intelligence"
        );
        assert_eq!(app.world().get::<Sprite>(unknown_railgun).unwrap().color, unknown_owner_color);
        for entity in [unknown.0, unknown.2, unknown.3, unknown.4, unknown.5] {
            assert_eq!(*app.world().get::<Visibility>(entity).unwrap(), Visibility::Hidden);
        }
        for satellite in &unknown_satellites {
            assert_eq!(*app.world().get::<Visibility>(*satellite).unwrap(), Visibility::Hidden);
        }
        for drone in &unknown_phalanxes {
            assert_eq!(*app.world().get::<Visibility>(*drone).unwrap(), Visibility::Hidden);
            assert_eq!(*app.world().get::<Pickable>(*drone).unwrap(), Pickable::IGNORE);
        }
    }

    // Private infrastructure follows control, but public strategic markers retain the owner.
    let alpha_before_capture = app.world().get::<Sprite>(enemy.0).unwrap().color.alpha();
    let elapsed_before_capture =
        app.world().get::<TweenAnim>(enemy.0).unwrap().tweenable().elapsed();
    app.world_mut().resource_mut::<Time>().advance_by(Duration::ZERO);
    app.world_mut().resource_mut::<Map>().get_mut(enemy_home).controlled = Some(1);
    app.update();
    let own_color = app.world().get::<Sprite>(own.1).unwrap().color;
    let enemy_owner_color = app.world().resource::<MultiplayerSession>().player_color(2).color();
    assert_eq!(app.world().get::<Sprite>(enemy.1).unwrap().color, enemy_owner_color);
    assert_eq!(app.world().get::<Sprite>(enemy_railgun).unwrap().color, enemy_owner_color);
    assert_eq!(app.world().get::<Sprite>(enemy.2).unwrap().color, own_color);
    assert_eq!(app.world().get::<Sprite>(enemy.3).unwrap().color, own_color);
    assert_eq!(app.world().get::<Sprite>(enemy.4).unwrap().color, own_color);
    assert_eq!(app.world().get::<Sprite>(enemy.5).unwrap().color, own_color);
    for satellite in &enemy_satellites {
        assert_eq!(app.world().get::<Sprite>(*satellite).unwrap().color, own_color);
    }
    for drone in &enemy_phalanxes {
        assert_eq!(app.world().get::<Sprite>(*drone).unwrap().color, own_color);
    }
    assert_eq!(app.world().get::<PlanetaryShieldCmp>(enemy.0).unwrap().color, Some(own_color));
    assert_eq!(
        app.world().get::<TweenAnim>(enemy.0).unwrap().tweenable().elapsed(),
        elapsed_before_capture,
        "changing controller must not restart the fade"
    );
    let alpha_after_capture = app.world().get::<Sprite>(enemy.0).unwrap().color.alpha();
    assert!((alpha_after_capture - alpha_before_capture).abs() < 1e-6);
    assert_eq!(
        app.world().get::<Transform>(own.2).unwrap().translation,
        gate_anchor,
        "the Jump Gate spins without orbiting its planet"
    );
    assert!(
        app.world().get::<Transform>(own.2).unwrap().rotation.angle_between(gate_rotation) > 0.01,
        "the anchored Jump Gate still spins around itself"
    );

    let camera =
        app.world_mut().query_filtered::<Entity, With<MainCamera>>().single(app.world()).unwrap();
    let Projection::Orthographic(projection) =
        &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
    else {
        panic!("map camera should use an orthographic projection");
    };
    projection.scale = MAX_ZOOM;
    // Let the exponential zoom fade settle before checking the hidden endpoint.
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    for world in [&own, &enemy] {
        assert_eq!(*app.world().get::<Visibility>(world.1).unwrap(), Visibility::Inherited);
        assert_eq!(*app.world().get::<Visibility>(world.2).unwrap(), Visibility::Inherited);
        assert_eq!(*app.world().get::<Visibility>(world.3).unwrap(), Visibility::Hidden);
        assert_eq!(*app.world().get::<Visibility>(world.4).unwrap(), Visibility::Hidden);
        assert_eq!(*app.world().get::<Visibility>(world.5).unwrap(), Visibility::Inherited);
    }
    for railgun in [own_railgun, enemy_railgun] {
        assert_eq!(*app.world().get::<Visibility>(railgun).unwrap(), Visibility::Inherited);
    }
    for satellite in own_satellites.iter().chain(&enemy_satellites) {
        assert_eq!(*app.world().get::<Visibility>(*satellite).unwrap(), Visibility::Hidden);
    }

    app.world_mut().resource_mut::<Map>().get_mut(enemy_home).is_destroyed = true;
    app.update();
    for entity in [enemy.0, enemy.1, enemy.2, enemy.3, enemy.4, enemy.5] {
        assert_eq!(*app.world().get::<Visibility>(entity).unwrap(), Visibility::Hidden);
    }
    assert_eq!(*app.world().get::<Visibility>(enemy_railgun).unwrap(), Visibility::Hidden);
    assert_eq!(*app.world().get::<Pickable>(enemy_railgun).unwrap(), Pickable::IGNORE);
    for satellite in &enemy_satellites {
        assert_eq!(*app.world().get::<Visibility>(*satellite).unwrap(), Visibility::Hidden);
    }
}

#[test]
fn territory_cells_blend_between_players_and_fade_away_without_popping() {
    let first = Color::srgb(0.2, 0.4, 0.8);
    let second = Color::srgb(0.9, 0.3, 0.15);
    let mut visibility = Visibility::Hidden;
    let mut material = ColorMaterial::default();
    let mut transition = TerritoryTransitionCmp::default();

    update_territory_visual(
        &mut visibility,
        &mut material,
        &mut transition,
        Some(first),
        true,
        0.58,
        true,
        true,
        0.0,
    );
    assert_eq!(visibility, Visibility::Inherited);
    assert_eq!(material.color, first.with_alpha(0.58));

    update_territory_visual(
        &mut visibility,
        &mut material,
        &mut transition,
        Some(second),
        true,
        0.58,
        true,
        true,
        TERRITORY_TRANSITION_SECONDS * 0.5,
    );
    assert_ne!(material.color, first.with_alpha(0.58));
    assert_ne!(material.color, second.with_alpha(0.58));
    assert_eq!(visibility, Visibility::Inherited);

    update_territory_visual(
        &mut visibility,
        &mut material,
        &mut transition,
        Some(second),
        true,
        0.58,
        true,
        true,
        TERRITORY_TRANSITION_SECONDS,
    );
    assert_eq!(material.color, second.with_alpha(0.58));

    update_territory_visual(
        &mut visibility,
        &mut material,
        &mut transition,
        None,
        false,
        0.58,
        true,
        true,
        TERRITORY_TRANSITION_SECONDS,
    );
    assert_eq!(material.color.alpha(), 0.0);
    assert_eq!(visibility, Visibility::Hidden);
}

#[test]
fn planet_selection_stops_camera_focus_and_preserves_the_origin_for_other_owners() {
    let map = Map::new(2, 0);
    let mut planet = map.planets[0].clone();
    let player = Player::new(1, planet.id);
    let mut state = UiState {
        mission: true,
        combat_report: Some(3),
        ..default()
    };
    let previous_origin = map.planets[1].id;
    state.mission_info.origin = previous_origin;

    for owner in [None, Some(2)] {
        planet.owned = owner;
        state.to_selected = true;
        state.focus_planet = Some(previous_origin);
        select_planet(&planet, &mut state, &player);
        assert_eq!(state.planet_selected, Some(planet.id));
        assert!(!state.to_selected);
        assert_eq!(state.focus_planet, None);
        assert!(!state.mission);
        assert_eq!(state.combat_report, None);
        assert_eq!(state.mission_info.origin, previous_origin);
    }
    for (owned, controlled) in [(Some(player.id), None), (None, Some(player.id))] {
        planet.owned = owned;
        planet.controlled = controlled;
        state.planet_selected = None;
        state.mission_info.origin = previous_origin;
        state.to_selected = true;
        select_planet(&planet, &mut state, &player);
        assert_eq!(state.planet_selected, Some(planet.id));
        assert!(!state.to_selected);
        assert_eq!(state.mission_info.origin, planet.id);
    }
}

#[test]
fn terraforming_world_can_be_focused_but_cannot_be_selected_for_its_shop() {
    let mut planet = Map::new(1, 0).planets.remove(0);
    planet.make_home_planet(1);
    planet.army.insert(Unit::Building(Building::Terraformer), 1);
    planet.terraforming = Some(TerraformingProject {
        owner: 1,
        target: PlanetKind::PLANETS.into_iter().find(|kind| *kind != planet.kind).unwrap(),
        ordered_turn: 1,
        level: 1,
    });
    let mut state = UiState::default();
    select_planet(&planet, &mut state, &Player::new(1, planet.id));
    assert_eq!(state.planet_selected, None);
    assert_eq!(state.focus_planet, Some(planet.id));
    assert!(planet.can_launch_mission(1));
}

#[test]
fn stationed_protection_world_can_become_a_new_mission_origin() {
    let mut model = GameModel::new([74; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let protected_world = model.players[1].home_planet;
    let mut state = UiState::default();
    assert!(!has_stationed_protection_fleet(model.map.get(protected_world), player.id));

    model
        .map
        .get_mut(protected_world)
        .army
        .dock_protector(player.id, Army::from([(Unit::Ship(Ship::LightFighter), 3)]));
    model.map.get_mut(protected_world).protection_permissions.insert(player.id);
    assert!(has_stationed_protection_fleet(model.map.get(protected_world), player.id));
    for icon in [
        Icon::Colonize,
        Icon::Attack,
        Icon::Spy,
        Icon::Sabotage,
        Icon::MissileStrike,
        Icon::Destroy,
        Icon::RailgunStrike,
    ] {
        assert!(action_blocked_by_active_protection(
            model.map.get(protected_world),
            player.id,
            icon,
        ));
    }
    assert!(!action_blocked_by_active_protection(
        model.map.get(protected_world),
        player.id,
        Icon::Protect,
    ));
    model.map.get_mut(protected_world).protection_permissions.remove(&player.id);
    assert!(!action_blocked_by_active_protection(
        model.map.get(protected_world),
        player.id,
        Icon::Attack,
    ));
    state.mission_info.origin = player.home_planet;
    select_planet(model.map.get(protected_world), &mut state, &player);
    assert_eq!(state.planet_selected, Some(protected_world));
    assert_eq!(state.mission_info.origin, protected_world);
}

#[test]
fn range_marker_idle_motion_meets_seamlessly_at_its_cycle_boundary() {
    let anchor = Vec2::new(-60.0, -55.0);
    for phase in [0.0, 0.4, PI, TAU - 0.1] {
        let (start_position, start_tilt) = range_marker_pose(anchor, 0.0, phase);
        let (end_position, end_tilt) = range_marker_pose(anchor, RANGE_MARKER_CYCLE_SECONDS, phase);
        assert!(start_position.abs_diff_eq(end_position, 1e-4));
        assert!((start_tilt - end_tilt).abs() < 1e-5);
    }
}

#[test]
fn range_marker_idle_motion_continues_while_visible() {
    let anchor = Vec2::new(-60.0, -55.0);
    let mut app = App::new();
    app.init_resource::<Time>().add_systems(Update, animate_range_markers);
    let marker = app
        .world_mut()
        .spawn((
            Transform::from_translation(anchor.extend(0.7)),
            Visibility::Inherited,
            RangeMarkerMotionCmp {
                anchor,
                elapsed: 0.0,
                phase: 0.4,
            },
        ))
        .id();

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(1));
    app.update();
    let moving = *app.world().get::<Transform>(marker).unwrap();
    assert!(moving.translation.truncate().distance(anchor) > 0.1);
    assert!(moving.rotation.angle_between(Quat::IDENTITY) > 0.001);

    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(3));
    app.update();
    let advanced = app.world().get::<Transform>(marker).unwrap();
    assert!(advanced.translation.distance(moving.translation) > 0.01);
}

#[test]
fn phalanx_drone_pseudo_orbits_are_distinct_and_loop_seamlessly() {
    let anchor = Vec2::new(-58.0, 58.0);
    let drones = (0..PHALANX_DRONE_COUNT)
        .map(|index| SensorPhalanxCmp {
            index,
            anchor,
            phase: 0.37,
        })
        .collect::<Vec<_>>();
    let starts = drones.iter().map(|drone| phalanx_drone_pose(drone, 0.0)).collect::<Vec<_>>();
    let ends = drones
        .iter()
        .map(|drone| phalanx_drone_pose(drone, PHALANX_DRONE_CYCLE_SECONDS))
        .collect::<Vec<_>>();

    for (start, end) in starts.iter().zip(ends) {
        assert!(start.translation.abs_diff_eq(end.translation, 1e-4));
        assert!(start.scale.abs_diff_eq(end.scale, 1e-4));
        assert!(start.rotation.angle_between(end.rotation) < 1e-3);
    }
    for first in 0..starts.len() {
        for second in first + 1..starts.len() {
            assert!(starts[first].translation.distance(starts[second].translation) > 1.0);
        }
    }
    let later = phalanx_drone_pose(&drones[0], 0.73);
    assert!(later.translation.distance(starts[0].translation) > 1.0);
    assert_ne!(later.translation.x - anchor.x, later.translation.y - anchor.y);
}

#[test]
fn jump_gate_hover_links_owned_and_permitted_enemy_gates() {
    let mut model = GameModel::new(
        [71; 32],
        GameRules {
            player_count: 2,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let player_id = player.id;
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    let other = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.id != home && planet.id != enemy)
        .unwrap()
        .id;
    let foreign = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && ![home, other, enemy].contains(&planet.id))
        .unwrap()
        .id;
    for id in [home, other, enemy, foreign] {
        model.map.get_mut(id).army.insert(Unit::Building(Building::JumpGate), 1);
    }
    model.map.get_mut(other).owned = Some(player.id);
    model.map.get_mut(other).controlled = Some(player.id);
    model.map.get_mut(foreign).owned = model.map.get(enemy).owned;
    model.map.get_mut(foreign).controlled = model.map.get(enemy).controlled;

    let gate_offset = Vec2::new(70.0, -30.0);
    let expected = jump_gate_link_particles(
        model.map.get(home).position + gate_offset,
        model.map.get(other).position + gate_offset,
        PlayerColor::for_player(player_id).color(),
        0.0,
        visual_noise(home as u32 ^ (other as u32).rotate_left(13)) * TAU,
        JumpGateHelixStyle::GateLink,
    )
    .len();
    assert!(expected > 0);

    let mut app = App::new();
    app.init_resource::<Time>()
        .init_resource::<Missions>()
        .init_resource::<Settings>()
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(MultiplayerSession::default())
        .insert_resource(UiState {
            jump_gate_hover: Some(home),
            ..default()
        })
        .add_systems(Update, (update_planet_defenses, update_jump_gate_links).chain());
    app.world_mut()
        .spawn((MainCamera, Projection::Orthographic(OrthographicProjection::default_2d())));
    let mut markers = BTreeMap::new();
    for planet in [home, other, enemy, foreign] {
        let marker = app
            .world_mut()
            .spawn((
                Transform::from_translation(gate_offset.extend(0.72)),
                Sprite::default(),
                Pickable::IGNORE,
                JumpGateCmp {
                    planet,
                },
            ))
            .id();
        app.world_mut().spawn(PlanetCmp::new(planet)).add_child(marker);
        markers.insert(planet, marker);
    }

    app.update();
    let visible_links = app.world_mut().query::<&JumpGateLinkCmp>().iter(app.world()).count();
    assert_eq!(visible_links, expected, "the enemy gate must not receive a preview link");
    assert!(!app.world().get::<Pickable>(markers[&enemy]).unwrap().is_hoverable);

    let enemy_expected = jump_gate_link_particles(
        app.world().resource::<Map>().get(home).position + gate_offset,
        app.world().resource::<Map>().get(enemy).position + gate_offset,
        PlayerColor::for_player(player_id).color(),
        0.0,
        visual_noise(home as u32 ^ (enemy as u32).rotate_left(13)) * TAU,
        JumpGateHelixStyle::GateLink,
    )
    .len();
    app.world_mut().resource_mut::<Map>().get_mut(enemy).protection_permissions.insert(player_id);
    app.update();
    assert_eq!(
        app.world_mut().query::<&JumpGateLinkCmp>().iter(app.world()).count(),
        expected + enemy_expected
    );
    assert!(app.world().get::<Pickable>(markers[&enemy]).unwrap().is_hoverable);
    assert_eq!(app.world().get::<Visibility>(markers[&enemy]), Some(&Visibility::Inherited));

    // Hovering an invited gate shows links to both owned gates, even when another
    // foreign gate also grants access. Foreign destinations cannot link to one another.
    app.world_mut().resource_mut::<Map>().get_mut(foreign).protection_permissions.insert(player_id);
    app.world_mut().resource_mut::<UiState>().jump_gate_hover = Some(enemy);
    let expected_from_enemy = [home, other]
        .into_iter()
        .map(|owned| {
            let map = app.world().resource::<Map>();
            jump_gate_link_particles(
                map.get(enemy).position + gate_offset,
                map.get(owned).position + gate_offset,
                PlayerColor::for_player(player_id).color(),
                0.0,
                visual_noise(enemy as u32 ^ (owned as u32).rotate_left(13)) * TAU,
                JumpGateHelixStyle::GateLink,
            )
            .len()
        })
        .sum::<usize>();
    app.update();
    assert_eq!(
        app.world_mut().query::<&JumpGateLinkCmp>().iter(app.world()).count(),
        expected_from_enemy
    );

    app.world_mut().resource_mut::<Map>().get_mut(enemy).protection_permissions.remove(&player_id);
    app.update();
    assert_eq!(app.world_mut().query::<&JumpGateLinkCmp>().iter(app.world()).count(), 0);
    assert!(!app.world().get::<Pickable>(markers[&enemy]).unwrap().is_hoverable);
}

#[test]
fn trading_post_hover_links_visible_adjacent_counterparties_in_both_directions() {
    let mut model = GameModel::new(
        [74; 32],
        GameRules {
            player_count: 3,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let player_id = player.id;
    let home = player.home_planet;
    let own = model
        .map
        .planets
        .iter()
        .find(|planet| {
            !planet.is_moon()
                && !model.players.iter().any(|candidate| candidate.home_planet == planet.id)
        })
        .unwrap()
        .id;
    let enemy = model.players[1].home_planet;
    let hidden_enemy = model.players[2].home_planet;
    model.map.get_mut(home).position = Vec2::ZERO;
    model.map.get_mut(own).position = Vec2::Y * Planet::SIZE;
    model.map.get_mut(enemy).position = Vec2::new(2.0, 0.25) * Planet::SIZE;
    model.map.get_mut(hidden_enemy).position = Vec2::X * Planet::SIZE * 10.0;
    model.map.get_mut(own).owned = Some(player_id);
    model.map.get_mut(own).controlled = Some(player_id);
    for id in [home, own] {
        model.map.get_mut(id).army.insert(Unit::Building(Building::TradingPost), 2);
    }
    for id in [enemy, hidden_enemy] {
        model.map.get_mut(id).army.insert(Unit::Building(Building::TradingPost), 1);
    }

    let offset = Vec2::new(-18.0, 26.0);
    let session = MultiplayerSession::default();
    let expected_link = |map: &Map, local: PlanetId, foreign: PlanetId| {
        trade_post_link_particles(
            map.get(local).position + offset,
            map.get(foreign).position + offset,
            session.player_color(player_id).color(),
            session.player_color(map.get(foreign).owned.unwrap()).color(),
            0.0,
            0.0,
        )
        .len()
    };
    let home_to_enemy = expected_link(&model.map, home, enemy);
    let own_to_enemy = expected_link(&model.map, own, enemy);
    assert!(home_to_enemy > 0 && own_to_enemy > 0);

    let mut app = App::new();
    app.init_resource::<Time>()
        .insert_resource(model.map)
        .insert_resource(player)
        .insert_resource(session)
        .insert_resource(UiState {
            range_preview: Some(MapRangePreview::TradingPost(home)),
            ..default()
        })
        .add_systems(Update, update_trade_post_links);
    for planet in [home, own, enemy, hidden_enemy] {
        app.world_mut().spawn((
            Transform::from_translation(offset.extend(TRADING_POST_DEPTH)),
            TradingPostCmp {
                planet,
            },
        ));
    }

    app.update();
    assert_eq!(
        app.world_mut().query::<&TradePostLinkCmp>().iter(app.world()).count(),
        home_to_enemy,
        "an owned post fans out only to visible enemy posts that can trade"
    );

    app.world_mut().resource_mut::<UiState>().range_preview =
        Some(MapRangePreview::TradingPost(enemy));
    app.update();
    assert_eq!(
        app.world_mut().query::<&TradePostLinkCmp>().iter(app.world()).count(),
        home_to_enemy + own_to_enemy,
        "an enemy post links back to every eligible owned post"
    );

    app.world_mut().resource_mut::<UiState>().range_preview =
        Some(MapRangePreview::TradingPost(hidden_enemy));
    app.update();
    assert_eq!(app.world_mut().query::<&TradePostLinkCmp>().iter(app.world()).count(), 0);

    app.world_mut().resource_mut::<UiState>().range_preview = None;
    app.update();
    assert_eq!(app.world_mut().query::<&TradePostLinkCmp>().iter(app.world()).count(), 0);
}

#[test]
fn jump_gate_shortcut_needs_two_owned_gates_and_opens_an_enabled_deploy_draft() {
    let mut model = GameModel::new(
        [72; 32],
        GameRules {
            player_count: 2,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    let other = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.id != home && planet.id != enemy)
        .unwrap()
        .id;
    model.map.get_mut(home).army.insert(Unit::Building(Building::JumpGate), Building::MAX_LEVEL);

    let settings = Settings {
        turn: 9,
        ..default()
    };
    let mut state = UiState::default();
    assert!(!jump_gate_network_available(&model.map, &player));
    assert!(!open_jump_gate_mission(&mut state, &settings, &model.map, &player, home));
    assert!(!state.mission, "upgrading one gate must not make it clickable");

    let other_planet = model.map.get_mut(other);
    other_planet.owned = Some(player.id);
    other_planet.controlled = Some(player.id);
    other_planet.army.insert(Unit::Building(Building::JumpGate), 1);

    assert!(jump_gate_network_available(&model.map, &player));
    assert!(open_jump_gate_mission(&mut state, &settings, &model.map, &player, home));
    assert!(state.mission);
    assert_eq!(state.mission_tab, MissionTab::NewMission);
    assert_eq!(state.mission_info.origin, home);
    assert_eq!(state.mission_info.destination, other);
    assert_eq!(state.mission_info.objective, Icon::Deploy);
    assert!(state.mission_info.jump_gate);
    assert!(state.jump_gate_history);
    assert!(!state.mission_info.army.has_army());
}

#[test]
fn jump_gate_shortcut_opens_protect_draft_for_permitted_enemy_gate() {
    let mut model = GameModel::new(
        [73; 32],
        GameRules {
            player_count: 2,
            ..default()
        },
    )
    .unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    model.map.get_mut(home).army.insert(Unit::Building(Building::JumpGate), 1);
    model.map.get_mut(enemy).army.insert(Unit::Building(Building::JumpGate), 1);
    assert!(!jump_gate_network_available(&model.map, &player));

    model.map.get_mut(enemy).protection_permissions.insert(player.id);
    assert!(jump_gate_network_available(&model.map, &player));
    let mut state = UiState::default();
    assert!(open_jump_gate_mission(&mut state, &Settings::default(), &model.map, &player, home,));
    assert_eq!(state.mission_info.destination, enemy);
    assert_eq!(state.mission_info.objective, Icon::Protect);
    assert_eq!(state.mission_info.protected_player, model.map.get(enemy).controlled);
    assert!(state.mission_info.jump_gate);

    model.map.get_mut(enemy).protection_permissions.remove(&player.id);
    assert!(!jump_gate_network_available(&model.map, &player));
}

#[test]
fn foreign_jump_gate_shortcut_prefers_current_then_home_then_another_owned_gate() {
    let mut model = GameModel::new([74; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    let others = model
        .map
        .planets
        .iter()
        .filter(|planet| !planet.is_moon() && ![home, enemy].contains(&planet.id))
        .take(2)
        .map(|planet| planet.id)
        .collect::<Vec<_>>();
    let (current, fallback) = (others[0], others[1]);
    let gate = Unit::Building(Building::JumpGate);
    for id in [home, current, fallback, enemy] {
        let planet = model.map.get_mut(id);
        planet.army.insert(gate, 1);
        if id != enemy {
            planet.owned = Some(player.id);
            planet.controlled = Some(player.id);
        }
    }
    model.map.get_mut(enemy).protection_permissions.insert(player.id);
    let settings = Settings {
        turn: 9,
        ..default()
    };
    for (preferred, expected) in [(current, current), (enemy, home), (usize::MAX, home)] {
        let mut state = UiState::default();
        state.mission_info.origin = preferred;
        assert!(open_jump_gate_mission(&mut state, &settings, &model.map, &player, enemy));
        assert_eq!(state.mission_info.origin, expected);
        assert_eq!(state.mission_info.destination, enemy);
    }
    // Keyboard planet selection can differ from the previous draft's origin.
    let mut state = UiState {
        planet_selected: Some(current),
        ..default()
    };
    state.mission_info.origin = home;
    assert!(open_jump_gate_mission(&mut state, &settings, &model.map, &player, enemy));
    assert_eq!(state.mission_info.origin, current);

    for (remove_gate, expected) in [(current, home), (home, fallback)] {
        model.map.get_mut(remove_gate).army.remove(&gate);
        let mut state = UiState {
            planet_selected: Some(current),
            mission_report: Some(123),
            mission_hover: Some(456),
            mission_hover_from_ui: true,
            jump_gate_hover: Some(enemy),
            ..default()
        };
        state.mission_info.origin = current;
        state.mission_info.destination = home;
        state.mission_info.army.insert(Unit::probe(), 3);
        assert!(open_jump_gate_mission(&mut state, &settings, &model.map, &player, enemy));
        assert!(state.mission);
        assert_eq!(state.mission_tab, MissionTab::NewMission);
        assert_eq!(state.mission_info.origin, expected);
        assert_eq!(state.mission_info.destination, enemy);
        assert_eq!(state.mission_info.objective, Icon::Protect);
        assert_eq!(state.mission_info.protected_player, model.map.get(enemy).controlled);
        assert!(state.mission_info.jump_gate);
        assert!(state.jump_gate_history);
        assert!(state.mission_info.army.is_empty());
        assert_eq!(state.planet_selected, None);
        assert_eq!(state.mission_report, None);
        assert_eq!(state.mission_hover, None);
        assert!(!state.mission_hover_from_ui);
        assert_eq!(state.jump_gate_hover, None);
    }

    // A destroyed gate or a foreign gate with our stationed fleet cannot serve as the origin.
    let mut state = UiState::default();
    state.mission_info.origin = fallback;
    model.map.get_mut(fallback).is_destroyed = true;
    assert!(!open_jump_gate_mission(&mut state, &settings, &model.map, &player, enemy));
    model.map.get_mut(fallback).is_destroyed = false;
    model.map.get_mut(fallback).owned = Some(2);
    model.map.get_mut(fallback).controlled = Some(2);
    model.map.get_mut(fallback).dock_protecting_fleet(player.id, Army::from([(Unit::probe(), 1)]));
    assert!(!open_jump_gate_mission(&mut state, &settings, &model.map, &player, enemy));
    assert!(!state.mission);
    assert!(!state.jump_gate_history);
    assert_eq!(state.mission_info.origin, fallback);
}

#[test]
fn protected_enemy_dock_and_gate_clicks_open_jump_drafts_and_require_a_valid_route() {
    use bevy::camera::RenderTarget;
    use bevy::picking::{
        backend::HitData,
        pointer::{Location, PointerId},
    };
    use bevy::window::WindowRef;

    let mut model = GameModel::new([75; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    let gate = Unit::Building(Building::JumpGate);
    for id in [home, enemy] {
        model.map.get_mut(id).army.insert(gate, 1);
        model.map.get_mut(id).army.insert(Unit::space_dock(), 1);
    }
    model.map.get_mut(enemy).protection_permissions.insert(player.id);
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<Settings>()
        .init_resource::<Missions>()
        .init_resource::<MultiplayerSession>()
        .insert_resource(player.clone())
        .insert_resource(model.map.clone())
        .add_systems(Startup, draw_map)
        .add_systems(Update, update_planet_defenses);
    let window = app.world_mut().spawn(Window::default()).id();
    let camera = app
        .world_mut()
        .spawn((
            Camera2d,
            MainCamera,
            Projection::Orthographic(OrthographicProjection::default_2d()),
        ))
        .id();
    app.update();
    let enemy_entity = app
        .world_mut()
        .query::<(Entity, &PlanetCmp)>()
        .iter(app.world())
        .find(|(_, planet)| planet.id == enemy)
        .unwrap()
        .0;
    let markers = app
        .world()
        .get::<Children>(enemy_entity)
        .unwrap()
        .iter()
        .filter(|&entity| {
            app.world().get::<SpaceDockCmp>(entity).is_some()
                || app.world().get::<JumpGateCmp>(entity).is_some()
        })
        .collect::<Vec<_>>();
    assert_eq!(markers.len(), 2);
    let location = Location {
        target: RenderTarget::Window(WindowRef::Entity(window)).normalize(Some(window)).unwrap(),
        position: Vec2::ZERO,
    };
    let hit = HitData::new(camera, 0.0, None, None);
    for zoom in [MIN_ZOOM, MAX_ZOOM] {
        if let Projection::Orthographic(projection) =
            &mut *app.world_mut().get_mut::<Projection>(camera).unwrap()
        {
            projection.scale = zoom;
        }
        app.update();
        for &marker in &markers {
            assert_eq!(app.world().get::<Visibility>(marker), Some(&Visibility::Inherited));
            assert!(app.world().get::<Pickable>(marker).unwrap().is_hoverable);
            for button in [PointerButton::Secondary, PointerButton::Primary] {
                let mut state = UiState {
                    planet_selected: Some(home),
                    ..default()
                };
                state.mission_info.origin = home;
                app.insert_resource(state);
                app.world_mut().trigger(Pointer::new(
                    PointerId::Mouse,
                    location.clone(),
                    Click {
                        button,
                        hit: hit.clone(),
                        duration: Duration::from_millis(50),
                        count: 1,
                    },
                    marker,
                ));
                let state = app.world().resource::<UiState>();
                assert_eq!(state.mission, button == PointerButton::Primary);
                if button == PointerButton::Primary {
                    assert_eq!(state.mission_tab, MissionTab::NewMission);
                    assert_eq!(state.mission_info.origin, home);
                    assert_eq!(state.mission_info.destination, enemy);
                    assert_eq!(state.mission_info.objective, Icon::Protect);
                    assert!(state.mission_info.jump_gate);
                    assert!(state.jump_gate_history);
                    assert_eq!(state.planet_selected, None);
                } else {
                    assert_eq!(state.planet_selected, Some(home));
                }
            }
        }
    }

    for invalid_route in 0..4 {
        let mut map = model.map.clone();
        match invalid_route {
            0 => {
                map.get_mut(enemy).protection_permissions.clear();
            },
            1 => {
                map.get_mut(enemy).army.remove(&gate);
            },
            2 => {
                map.get_mut(home).army.remove(&gate);
            },
            _ => {
                map.get_mut(enemy).is_destroyed = true;
            },
        }
        app.insert_resource(map);
        app.insert_resource(UiState::default());
        app.update();
        for &marker in &markers {
            assert!(!app.world().get::<Pickable>(marker).unwrap().is_hoverable);
            // Recheck live access even if a stale pointer event arrives after permission changes.
            app.world_mut().trigger(Pointer::new(
                PointerId::Mouse,
                location.clone(),
                Click {
                    button: PointerButton::Primary,
                    hit: hit.clone(),
                    duration: Duration::from_millis(50),
                    count: 1,
                },
                marker,
            ));
            assert!(!app.world().resource::<UiState>().mission);
        }
    }
}

fn range_intelligence_report(planet: &Planet, player: &Player, probes: usize) -> MissionReport {
    MissionReport {
        id: planet.id as u64,
        turn: 2,
        scout_probes: probes,
        surviving_attacker: Army::from([(Unit::probe(), probes)]),
        surviving_defender: planet.army.clone(),
        destination_owned: planet.owned,
        destination_controlled: planet.controlled,
        ..empty_report(
            Mission {
                owner: player.id,
                origin: player.home_planet,
                destination: planet.id,
                objective: Icon::Spy,
                army: Army::from([(Unit::probe(), 78)]),
                ..default()
            },
            planet.clone(),
        )
    }
}

#[test]
fn infrastructure_ranges_require_intelligence_and_keep_unseen_changes_private() {
    for (building, probes, known_radius, upgraded_radius) in [
        (Building::SensorPhalanx, 11, 250.0, 550.0),
        (Building::OrbitalRailgun, 21, 400.0, 1_000.0),
        (Building::TradingPost, 11, 300.0, 750.0),
        (Building::OrbitalRadar, 16, 275.0, 635.0),
    ] {
        let unit = Unit::Building(building);
        let mut planet =
            Planet::new(1, "Enemy".into(), Vec2::ZERO, building == Building::OrbitalRadar, 1.0);
        planet.owned = Some(2);
        planet.controlled = Some(2);
        planet.army.insert(unit, 2);
        let mut player = Player::new(1, 0);
        let radius = |planet: &Planet, player: &Player| {
            infrastructure_preview_radius(planet, player, &[], building)
        };
        assert_eq!(radius(&planet, &player), 0.0);
        player.push_report(range_intelligence_report(&planet, &player, probes - 1));
        assert_eq!(radius(&planet, &player), 0.0, "insufficient intelligence for {building:?}");

        player.push_report(range_intelligence_report(&planet, &player, probes));
        assert!((radius(&planet, &player) - known_radius).abs() < 0.001);
        planet.army.insert(unit, 5);
        assert!(
            (radius(&planet, &player) - known_radius).abs() < 0.001,
            "unseen upgrade of {building:?}"
        );
        assert!((radius(&planet, &Player::new(2, planet.id)) - upgraded_radius).abs() < 0.001);

        planet.army.remove(&unit);
        let expected = if building == Building::OrbitalRailgun {
            0.0
        } else {
            known_radius
        };
        assert!(
            (radius(&planet, &player) - expected).abs() < 0.001,
            "only public Railgun destruction overrides stale intelligence"
        );
        planet.army.insert(unit, 5);
        planet.controlled = Some(player.id);
        assert!((radius(&planet, &player) - upgraded_radius).abs() < 0.001);
        planet.army.remove(&unit);
        assert_eq!(radius(&planet, &player), 0.0);
        planet.army.insert(unit, 5);
        planet.is_destroyed = true;
        assert_eq!(radius(&planet, &player), 0.0);
    }
}

#[test]
fn scanner_ranges_follow_hover_and_only_revealed_enemy_levels() {
    let mut model = GameModel::new([31; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    model.players[0].color = PlayerColor::new(4).unwrap();
    let player = model.players[0].clone();
    let scanner_color = player.color().color();
    let home = player.home_planet;
    let enemy = model.players[1].home_planet;
    let enemy_color = model.players[1].color().color();
    model.map.get_mut(home).position = Vec2::ZERO;
    model.map.get_mut(enemy).position = Vec2::X * Planet::SIZE * 3.5;
    let moons = model.map.moons().iter().map(|moon| moon.id).collect::<Vec<_>>();
    let moon = moons[0];
    let enemy_moon = moons[1];
    model.map.get_mut(moon).controlled = Some(player.id);
    model.map.get_mut(enemy_moon).controlled = Some(model.players[1].id);
    for id in [home, enemy] {
        model.map.get_mut(id).army.insert(Unit::Building(Building::SensorPhalanx), 2);
        model.map.get_mut(id).army.insert(Unit::Building(Building::OrbitalRailgun), 2);
        model.map.get_mut(id).army.insert(Unit::Building(Building::TradingPost), 5);
    }
    for id in [moon, enemy_moon] {
        model.map.get_mut(id).army.insert(Unit::Building(Building::OrbitalRadar), 3);
    }
    let reports =
        [enemy, enemy_moon].map(|id| range_intelligence_report(model.map.get(id), &player, 21));
    // The renderer must use the level in those reports, even after an unseen upgrade or capture.
    for id in [enemy, enemy_moon] {
        let planet = model.map.get_mut(id);
        for building in [
            Building::SensorPhalanx,
            Building::OrbitalRailgun,
            Building::TradingPost,
            Building::OrbitalRadar,
        ] {
            if planet.has(&Unit::Building(building)) {
                planet.army.insert(Unit::Building(building), Building::MAX_LEVEL);
            }
        }
        planet.controlled = None;
    }
    let mut session = MultiplayerSession::default();
    session.active_game = Some(GameRecord {
        submitted_players: Vec::new(),
        id: GameId::new("railgun-range-color-test"),
        code: GameCode::new("ABCDEF"),
        revision: 0,
        saved_at: 1_700_000_000,
        max_players: 2,
        status: model.status,
        persisted: PersistedGame::new(model.clone()),
        members: vec![],
    });
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy_kira_audio::AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<Settings>()
        .init_resource::<Missions>()
        .insert_resource(session)
        .insert_resource(model.map)
        .insert_resource(player)
        .add_systems(Startup, draw_map)
        .add_systems(Update, (update_planet_defenses, update_planet_info).chain());
    let camera = app.world_mut().spawn((Camera2d, MainCamera)).id();
    let window = app.world_mut().spawn(Window::default()).id();

    for has_intelligence in [false, true, false] {
        app.world_mut().resource_mut::<Player>().reports = if has_intelligence {
            reports.to_vec()
        } else {
            vec![]
        };
        for (hover, preview, selected, expected) in [
            (Some(home), None, None, None),
            (None, Some(MapRangePreview::SensorPhalanx(home)), None, Some((home, 250.0))),
            (None, Some(MapRangePreview::OrbitalRailgun(home)), None, Some((home, 400.0))),
            (None, Some(MapRangePreview::TradingPost(home)), None, Some((home, 750.0))),
            (
                None,
                Some(MapRangePreview::TradingPost(enemy)),
                None,
                has_intelligence.then_some((enemy, 750.0)),
            ),
            (Some(moon), None, Some(home), Some((moon, 395.0))),
            (None, None, Some(moon), None),
            (
                None,
                Some(MapRangePreview::SensorPhalanx(enemy)),
                None,
                has_intelligence.then_some((enemy, 250.0)),
            ),
            (
                None,
                Some(MapRangePreview::OrbitalRailgun(enemy)),
                None,
                has_intelligence.then_some((enemy, 400.0)),
            ),
            (Some(enemy_moon), None, None, has_intelligence.then_some((enemy_moon, 395.0))),
        ] {
            app.insert_resource(UiState {
                planet_hover: hover,
                range_preview: preview,
                planet_selected: selected,
                ..default()
            });
            app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(100));
            app.update();
            let world = app.world_mut();
            let mut scanners = world.query_filtered::<(
                &ChildOf,
                &Visibility,
                &Mesh2d,
                &MeshMaterial2d<ColorMaterial>,
            ), With<ScannerCmp>>();
            let mut visible = 0;
            let mut outer_radius = 0.0_f32;
            for (parent, visibility, mesh, material) in scanners.iter(world) {
                let id = world.get::<PlanetCmp>(parent.parent()).unwrap().id;
                assert_eq!(
                    *visibility == Visibility::Inherited,
                    expected.is_some_and(|(expected_id, _)| expected_id == id)
                );
                if expected.is_none_or(|(expected_id, _)| expected_id != id) {
                    continue;
                }
                visible += 1;
                assert_eq!(
                    world.resource::<Assets<ColorMaterial>>().get(&material.0).unwrap().color,
                    if id == enemy || id == enemy_moon {
                        enemy_color
                    } else {
                        scanner_color
                    }
                );
                let positions = world
                    .resource::<Assets<Mesh>>()
                    .get(&mesh.0)
                    .unwrap()
                    .attribute(Mesh::ATTRIBUTE_POSITION)
                    .unwrap()
                    .as_float3()
                    .unwrap();
                let radius = positions
                    .iter()
                    .map(|p| Vec2::new(p[0], p[1]).length())
                    .reduce(f32::max)
                    .unwrap();
                let expected_radius = expected.unwrap().1;
                assert!(radius <= expected_radius + 0.01, "decorative arcs stay inside the range");
                outer_radius = outer_radius.max(radius);
            }
            assert_eq!(
                visible,
                if expected.is_some() {
                    3
                } else {
                    0
                }
            );
            if let Some((_, expected_radius)) = expected {
                assert!(
                    (outer_radius - expected_radius).abs() < 0.01,
                    "scanner reaches the infrastructure's exact range"
                );
            }
        }
        // Exercise actual marker hover and exit, including all three Phalanx drones.
        use bevy::camera::RenderTarget;
        use bevy::picking::{
            backend::HitData,
            pointer::{Location, PointerId},
        };
        use bevy::window::WindowRef;
        for drone in test_phalanxes(app.world_mut(), enemy) {
            assert_eq!(app.world().get::<Pickable>(drone).unwrap().is_hoverable, has_intelligence);
            if !has_intelligence {
                continue;
            }
            let location = Location {
                target: RenderTarget::Window(WindowRef::Entity(window))
                    .normalize(Some(window))
                    .unwrap(),
                position: Vec2::ZERO,
            };
            let hit = HitData::new(camera, 0.0, None, None);
            app.world_mut().trigger(Pointer::new(
                PointerId::Mouse,
                location.clone(),
                Over {
                    hit: hit.clone(),
                },
                drone,
            ));
            assert_eq!(
                app.world().resource::<UiState>().range_preview,
                Some(MapRangePreview::SensorPhalanx(enemy))
            );
            app.world_mut().trigger(Pointer::new(
                PointerId::Mouse,
                location,
                Out {
                    hit,
                },
                drone,
            ));
            assert_eq!(app.world().resource::<UiState>().range_preview, None);
        }
    }

    // Absent infrastructure and a destroyed world have no range to display.
    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(home)
        .army
        .remove(&Unit::Building(Building::SensorPhalanx));
    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(home)
        .army
        .remove(&Unit::Building(Building::OrbitalRailgun));
    app.world_mut().resource_mut::<Map>().get_mut(moon).is_destroyed = true;
    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(home)
        .army
        .remove(&Unit::Building(Building::TradingPost));
    app.world_mut().resource_mut::<Map>().get_mut(enemy).position = Vec2::X * Planet::SIZE * 4.01;
    for (hover, preview) in [
        (None, Some(MapRangePreview::SensorPhalanx(home))),
        (None, Some(MapRangePreview::OrbitalRailgun(home))),
        (None, Some(MapRangePreview::TradingPost(home))),
        (None, Some(MapRangePreview::TradingPost(enemy))),
        (Some(moon), None),
    ] {
        {
            let mut state = app.world_mut().resource_mut::<UiState>();
            state.planet_hover = hover;
            state.range_preview = preview;
        }
        app.update();
        let world = app.world_mut();
        let mut scanners = world.query_filtered::<(&ChildOf, &Visibility), With<ScannerCmp>>();
        let visible = scanners
            .iter(world)
            .filter(|(_, visibility)| **visibility == Visibility::Inherited)
            .map(|(parent, _)| world.get::<PlanetCmp>(parent.parent()).unwrap().id)
            .collect::<Vec<_>>();
        assert!(visible.is_empty(), "hover={hover:?}, preview={preview:?}: {visible:?}");
    }
}

#[test]
fn home_crown_tracks_the_measured_name_width() {
    let mut app = App::new();
    app.add_systems(Update, position_home_crown);
    let name = app.world_mut().spawn((PlanetNameCmp, bevy::text::TextLayoutInfo::default())).id();
    let crown = app.world_mut().spawn((HomeCrownCmp, Transform::default(), ChildOf(name))).id();
    for width in [40.0, 180.0, 75.0] {
        app.world_mut().get_mut::<bevy::text::TextLayoutInfo>(name).unwrap().size =
            Vec2::new(width, 18.0);
        app.update();
        let transform = app.world().get::<Transform>(crown).unwrap();
        let crown_right =
            transform.translation.x * PLANET_NAME_RASTER_SCALE + TITLE_TEXT_SIZE * 0.5;
        assert!(crown_right < -width * PLANET_NAME_RASTER_SCALE * 0.5);
        assert!(
            (crown_right + width * PLANET_NAME_RASTER_SCALE * 0.5 + TITLE_TEXT_SIZE * 0.2).abs()
                < 0.001
        );
        assert_eq!(transform.translation.y, 0.0);
    }
}

#[test]
fn home_map_label_and_crown_follow_the_locally_projected_player() {
    let model = GameModel::new([31; 32], GameRules::default()).unwrap();
    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy_kira_audio::AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<MultiplayerSession>()
        .insert_resource(Settings {
            show_info: false,
            ..default()
        })
        .init_resource::<Missions>()
        .insert_resource(model.map.clone())
        .insert_resource(model.players[0].clone())
        .add_systems(Startup, draw_map)
        .add_systems(Update, (update_planet_info, sync_home_crown).chain());
    app.world_mut().spawn((Camera2d, MainCamera));

    for player in &model.players {
        app.insert_resource(player.clone());
        let other = model.map.planets.iter().find(|p| p.id != player.home_planet).unwrap().id;
        for (hover, show_info) in [
            (None, false),
            (Some(player.home_planet), false),
            (Some(other), false),
            (None, false),
            (None, true),
            (None, false),
        ] {
            app.world_mut().resource_mut::<UiState>().planet_hover = hover;
            app.world_mut().resource_mut::<Settings>().show_info = show_info;
            app.update();
            let world = app.world_mut();
            let mut names = world.query_filtered::<(&ChildOf, &Visibility), With<PlanetNameCmp>>();
            for (parent, visibility) in names.iter(world) {
                let id = world.get::<PlanetCmp>(parent.parent()).unwrap().id;
                assert_eq!(*visibility == Visibility::Inherited, hover == Some(id) || show_info);
            }
        }
        let world = app.world_mut();
        assert!(world.query::<&Text2d>().iter(world).all(|text| text.0 != "HOME"));
        let mut crowns = world.query_filtered::<(&ChildOf, &Sprite), With<HomeCrownCmp>>();
        let markers = crowns.iter(world).collect::<Vec<_>>();
        assert_eq!(markers.len(), 1);
        let (parent, sprite) = markers[0];
        assert_eq!(sprite.color, HOME_PLANET_COLOR);
        let name = parent.parent();
        let scale = world.get::<Transform>(name).unwrap().scale.x;
        let FontSize::Px(font_size) = world.get::<TextFont>(name).unwrap().font_size else {
            panic!("expected a fixed raster font size");
        };
        assert_eq!(font_size * scale, TITLE_TEXT_SIZE);
        assert!(font_size >= TITLE_TEXT_SIZE / MIN_ZOOM);
        assert!(
            (sprite.custom_size.unwrap().x * scale * HOME_CROWN_TEXTURE_CONTENT - TITLE_TEXT_SIZE)
                .abs()
                < 0.001
        );
        let image = world.resource::<Assets<Image>>().get(&sprite.image).unwrap();
        assert_eq!(image.sampler, ImageSampler::linear());
        assert_eq!(image.texture_descriptor.mip_level_count, HOME_CROWN_TEXTURE_SIZE.ilog2() + 1);
        let data = image.data.as_ref().unwrap();
        let mip_start = HOME_CROWN_TEXTURE_SIZE.pow(2) * 4;
        assert!(data[mip_start..]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| (1..255).contains(&pixel[3])));
        let planet_entity = world.get::<ChildOf>(parent.parent()).unwrap().parent();
        assert_eq!(world.get::<PlanetCmp>(planet_entity).unwrap().id, player.home_planet);
    }
}

#[test]
fn empty_orbitals_shortcut_only_appears_while_inspecting_an_owned_planet() {
    let mut model = GameModel::new([41; 32], GameRules::default()).unwrap();
    let player = model.players[0].clone();
    let home = player.home_planet;
    model.map.get_mut(home).army.retain(|unit, _| !unit.is_orbital());

    let mut app = App::new();
    app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<WorldAssets>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<ColorMaterial>>()
        .init_resource::<Time>()
        .init_resource::<UiState>()
        .init_resource::<Settings>()
        .init_resource::<Missions>()
        .init_resource::<MultiplayerSession>()
        .insert_resource(model.map)
        .insert_resource(player)
        .add_systems(Startup, draw_map)
        .add_systems(Update, update_planet_info);
    app.world_mut().spawn((Camera2d, MainCamera));
    app.update();

    let planet_entity = app
        .world_mut()
        .query::<(Entity, &PlanetCmp)>()
        .iter(app.world())
        .find(|(_, planet)| planet.id == home)
        .unwrap()
        .0;
    let orbital_icon = app
        .world()
        .get::<Children>(planet_entity)
        .unwrap()
        .iter()
        .find(|&child| app.world().get::<Icon>(child) == Some(&Icon::Orbitals))
        .unwrap();

    assert_eq!(app.world().get::<Visibility>(orbital_icon), Some(&Visibility::Hidden));

    app.world_mut().resource_mut::<UiState>().planet_hover = Some(home);
    app.update();
    assert_eq!(app.world().get::<Visibility>(orbital_icon), Some(&Visibility::Inherited));

    app.world_mut().resource_mut::<UiState>().planet_hover = None;
    app.update();
    assert_eq!(app.world().get::<Visibility>(orbital_icon), Some(&Visibility::Hidden));

    app.world_mut().resource_mut::<UiState>().world_shortcut_hover = Some(home);
    app.update();
    assert_eq!(app.world().get::<Visibility>(orbital_icon), Some(&Visibility::Inherited));

    app.world_mut().resource_mut::<UiState>().world_shortcut_hover = None;
    app.world_mut()
        .resource_mut::<Map>()
        .get_mut(home)
        .army
        .insert(Unit::Building(Building::SolarSatellite), 1);
    app.update();
    assert_eq!(app.world().get::<Visibility>(orbital_icon), Some(&Visibility::Inherited));
}

#[test]
fn modal_game_menus_hide_planet_details_even_with_selection_and_show_info() {
    for menu in [GameState::GameMenu, GameState::Settings, GameState::EndGame] {
        let mut app = App::new();
        app.add_plugins(bevy::state::app::StatesPlugin)
            .init_state::<GameState>()
            .insert_resource(UiState {
                planet_hover: Some(1),
                planet_selected: Some(1),
                ..default()
            })
            .insert_resource(Settings {
                show_info: true,
                ..default()
            })
            .add_systems(OnEnter(menu), hide_planet_details);

        let planet = app.world_mut().spawn((PlanetCmp::new(1), Visibility::Inherited)).id();
        let name = app.world_mut().spawn((PlanetNameCmp, Visibility::Inherited)).id();
        let resources = app.world_mut().spawn((PlanetResourcesCmp, Visibility::Inherited)).id();
        let icon = app.world_mut().spawn((Icon::Fleet, Visibility::Inherited)).id();
        let scanner = app.world_mut().spawn((ScannerCmp::default(), Visibility::Inherited)).id();
        let defense = app.world_mut().spawn((SpaceDockCmp, Visibility::Inherited)).id();
        let details = [name, resources, icon, scanner];
        app.world_mut().entity_mut(planet).add_children(&details).add_child(defense);

        app.update();
        for entity in details {
            assert_eq!(*app.world().get::<Visibility>(entity).unwrap(), Visibility::Inherited);
        }

        app.world_mut().resource_mut::<NextState<GameState>>().set(menu);
        app.update();

        assert_eq!(*app.world().resource::<State<GameState>>().get(), menu);
        for entity in details {
            assert_eq!(*app.world().get::<Visibility>(entity).unwrap(), Visibility::Hidden);
        }
        for entity in [planet, defense] {
            assert_eq!(*app.world().get::<Visibility>(entity).unwrap(), Visibility::Inherited);
        }
        assert_eq!(app.world().resource::<UiState>().planet_selected, Some(1));
        assert!(app.world().resource::<Settings>().show_info);
    }
}

#[test]
fn end_turn_keeps_its_label_and_disables_only_blocking_shared_choices() {
    let mut app = App::new();
    app.insert_resource(State::new(GameState::Playing))
        .insert_resource(Player::new(1, 0))
        .init_resource::<UiState>()
        .init_resource::<PendingTurnCommands>()
        .add_systems(Update, update_end_turn);
    let button = app
        .world_mut()
        .spawn((
            Visibility::Inherited,
            Text::new("End turn"),
            TextColor::WHITE,
            ImageNode::default(),
            Pickable::default(),
            EndTurnButtonCmp,
            MainButtonLabelCmp,
        ))
        .id();
    let cases = [
        (
            UiState {
                allied_mission: true,
                ..default()
            },
            true,
        ),
        (
            UiState {
                joint_attack_open: Some(9),
                ..default()
            },
            false,
        ),
        (
            UiState {
                trading_post_open: Some(2),
                ..default()
            },
            false,
        ),
        (UiState::default(), true),
    ];
    for (state, enabled) in cases {
        *app.world_mut().resource_mut::<UiState>() = state;
        app.update();
        assert_eq!(app.world().get::<Text>(button).unwrap().0, "End turn");
        assert_eq!(app.world().get::<Pickable>(button).unwrap().is_hoverable, enabled);
        assert_eq!(app.world().get::<ImageNode>(button).unwrap().color == Color::WHITE, enabled);
    }
}

#[test]
fn end_turn_button_tracks_window_size_without_moving_from_the_corner() {
    let mut app = App::new();
    app.insert_resource(State::new(GameState::Playing))
        .insert_resource(Player::new(1, 0))
        .init_resource::<UiState>()
        .init_resource::<PendingTurnCommands>()
        .add_systems(Update, update_end_turn);
    let window = app.world_mut().spawn(Window::default()).id();
    let button = app
        .world_mut()
        .spawn((
            Node::default(),
            Visibility::Inherited,
            ImageNode::default(),
            Pickable::default(),
            EndTurnButtonCmp,
        ))
        .id();
    let label = app
        .world_mut()
        .spawn((Text::new("End turn"), TextFont::default(), MainButtonLabelCmp))
        .id();

    for (size, scale) in [((1600, 900), 1.0), ((2560, 1440), 1.25), ((800, 600), 0.70710677)] {
        app.world_mut().get_mut::<Window>(window).unwrap().resolution = size.into();
        app.update();
        let node = app.world().get::<Node>(button).unwrap();
        assert_eq!(node.width, Val::Px(MAIN_BUTTON_WIDTH * scale));
        assert_eq!(node.height, Val::Px(MAIN_BUTTON_HEIGHT * scale));
        assert_eq!(node.bottom, Val::Px(MAIN_BUTTON_BOTTOM * scale));
        assert_eq!(node.right, Val::Px(MAIN_BUTTON_RIGHT * scale));
        assert!(matches!(
            app.world().get::<TextFont>(label).unwrap().font_size,
            FontSize::Px(value) if (value - BUTTON_TEXT_SIZE * scale).abs() < 0.01
        ));
    }
}

#[test]
fn local_practice_end_turn_stays_enabled_without_waiting_for_other_players() {
    let mut session = MultiplayerSession::default();
    session.local_practice = true;
    let mut app = App::new();
    app.insert_resource(State::new(GameState::Playing))
        .insert_resource(Player::new(1, 0))
        .insert_resource(session)
        .insert_resource(UiState {
            allied_mission: true,
            ..default()
        })
        .init_resource::<PendingTurnCommands>()
        .add_systems(Update, update_end_turn);
    let button = app
        .world_mut()
        .spawn((
            Visibility::Inherited,
            Text::new("End turn"),
            ImageNode::default(),
            Pickable::default(),
            EndTurnButtonCmp,
            MainButtonLabelCmp,
        ))
        .id();
    let waiting = app.world_mut().spawn((Visibility::Inherited, EndTurnLabelCmp)).id();
    for submission in [SubmissionState::Draft, SubmissionState::Sending, SubmissionState::Retry] {
        app.world_mut().resource_mut::<PendingTurnCommands>().submission = submission;
        app.update();
        assert_eq!(app.world().get::<Text>(button).unwrap().0, "End turn");
        assert!(app.world().get::<Pickable>(button).unwrap().is_hoverable);
        assert_eq!(*app.world().get::<Visibility>(waiting).unwrap(), Visibility::Hidden);
    }
}

#[test]
fn modal_game_menus_hide_turn_controls() {
    let mut app = App::new();
    app.insert_resource(State::new(GameState::Playing))
        .insert_resource(Player::new(1, 0))
        .insert_resource(UiState {
            end_turn: true,
            ..default()
        })
        .insert_resource(PendingTurnCommands {
            submission: SubmissionState::Accepted,
            ..default()
        })
        .add_systems(Update, update_end_turn);
    let button = app
        .world_mut()
        .spawn((Visibility::Hidden, Text::new("End turn"), EndTurnButtonCmp, MainButtonLabelCmp))
        .id();
    let waiting = app.world_mut().spawn((Visibility::Hidden, EndTurnLabelCmp)).id();
    let spectator = app.world_mut().spawn((Visibility::Hidden, SpectatorLabelCmp)).id();

    app.update();
    assert_eq!(*app.world().get::<Visibility>(button).unwrap(), Visibility::Inherited);
    assert_eq!(*app.world().get::<Visibility>(waiting).unwrap(), Visibility::Inherited);
    assert_eq!(app.world().get::<Text>(button).unwrap().0, "End turn");
    assert_eq!(*app.world().get::<Visibility>(spectator).unwrap(), Visibility::Hidden);

    for state in [GameState::GameMenu, GameState::Settings, GameState::EndGame] {
        app.insert_resource(State::new(state));
        app.update();
        for entity in [button, waiting, spectator] {
            assert_eq!(
                *app.world().get::<Visibility>(entity).unwrap(),
                Visibility::Hidden,
                "{state:?} leaves a turn control visible"
            );
        }
    }
}

#[test]
fn ownership_cells_render_above_background_in_local_and_multiplayer_games() {
    for player_count in [1, 2] {
        let mut model = GameModel::new(
            [7; 32],
            GameRules {
                player_count,
                practice_mode: player_count == 1,
                ..default()
            },
        )
        .unwrap();
        if player_count == 2 {
            model.players[0].color = PlayerColor::new(4).unwrap();
        }
        model.start().unwrap();
        let player = model.players[0].clone();
        let expected_color = player.color().color();
        if player_count == 1 {
            assert_eq!(expected_color, OWN_COLOR, "local games default to blue");
        }
        let home = player.home_planet;
        let public_enemy = (player_count == 2).then(|| model.players[1].home_planet);
        let public_enemy_color = public_enemy.map(|_| model.players[1].color().color());
        let planet_count = model.map.planets.len();
        let mut session = MultiplayerSession::default();
        session.local_practice = player_count == 1;
        session.active_game = Some(GameRecord {
            submitted_players: Vec::new(),
            id: GameId::new("voronoi-test"),
            code: GameCode::new("ABCDEF"),
            revision: 0,
            saved_at: 1_700_000_000,
            max_players: player_count,
            status: model.status,
            persisted: PersistedGame::new(model.clone()),
            members: vec![],
        });
        let mut app = App::new();
        app.add_plugins(TransformPlugin)
            .init_resource::<Time>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<ColorMaterial>>()
            .init_resource::<Settings>()
            .insert_resource(model.map)
            .insert_resource(Missions(model.missions))
            .insert_resource(player)
            .insert_resource(session)
            .add_systems(
                Startup,
                |mut commands: Commands,
                 map: Res<Map>,
                 mut meshes: ResMut<Assets<Mesh>>,
                 mut materials: ResMut<Assets<ColorMaterial>>| {
                    spawn_voronoi_cells(&mut commands, &map, &mut meshes, &mut materials);
                },
            )
            .add_systems(Update, update_voronoi);
        app.update();

        let world = app.world_mut();
        let mut cells = world.query::<(
            Entity,
            &VoronoiCmp,
            &Visibility,
            &GlobalTransform,
            &Mesh2d,
            &MeshMaterial2d<ColorMaterial>,
        )>();
        assert_eq!(cells.iter(world).count(), planet_count);
        let mut home_entity = None;
        let mut public_enemy_entity = None;
        for (entity, cell, visibility, transform, mesh, material) in cells.iter(world) {
            assert!(transform.translation().z > BACKGROUND_Z);
            assert!(transform.translation().z < PLANET_Z);
            let positions = world
                .resource::<Assets<Mesh>>()
                .get(&mesh.0)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            assert!(positions.iter().all(|position| position[2] == 0.0));
            if cell.0 == home {
                home_entity = Some(entity);
                assert_eq!(*visibility, Visibility::Inherited);
                assert_eq!(
                    world.resource::<Assets<ColorMaterial>>().get(&material.0).unwrap().color,
                    expected_color.with_alpha(0.01)
                );
            } else {
                if Some(cell.0) == public_enemy {
                    public_enemy_entity = Some(entity);
                }
                assert_eq!(*visibility, Visibility::Hidden, "unknown territory stays hidden");
            }
        }
        let home_entity = home_entity.expect("home world has an ownership cell");
        let mut edges = world.query::<(
            &VoronoiEdgeCmp,
            &VoronoiEdgeSideCmp,
            &Visibility,
            &Transform,
            &GlobalTransform,
            &MeshMaterial2d<ColorMaterial>,
        )>();
        let mut home_edges = 0;
        let mut shared_edges = HashMap::<_, Vec<_>>::new();
        for (edge, side, visibility, transform, global_transform, material) in edges.iter(world) {
            assert!(global_transform.translation().z > VORONOI_Z);
            assert!(global_transform.translation().z < PLANET_Z);
            shared_edges
                .entry(edge.key)
                .or_default()
                .push((side.0, transform.translation.truncate()));
            if edge.planet == home {
                home_edges += 1;
                assert_eq!(*visibility, Visibility::Inherited);
                assert_eq!(
                    world.resource::<Assets<ColorMaterial>>().get(&material.0).unwrap().color,
                    expected_color.with_alpha(0.58)
                );
            }
        }
        assert!(home_edges >= 3);
        let (first, second) = shared_edges
            .values()
            .find_map(|edges| (edges.len() == 2).then(|| (edges[0], edges[1])))
            .expect("generated map has at least one shared Voronoi edge");
        assert!(first.0.dot(second.0) < -0.99, "shared edges point into opposite cells");
        assert!((first.1 + second.1).length() < 0.01, "shared lines straddle the boundary");
        assert!(
            (first.1.distance(second.1) - 1.0).abs() < 0.01,
            "shared lines are one pixel apart"
        );

        if let Some(enemy) = public_enemy {
            let enemy_entity = public_enemy_entity.unwrap();
            let enemy_material =
                app.world().get::<MeshMaterial2d<ColorMaterial>>(enemy_entity).unwrap().0.clone();
            app.world_mut().resource_mut::<Map>().get_mut(enemy).army.insert(Unit::space_dock(), 1);
            app.update();
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_secs_f32(TERRITORY_TRANSITION_SECONDS));
            app.update();
            assert_eq!(
                *app.world().get::<Visibility>(enemy_entity).unwrap(),
                Visibility::Inherited
            );
            assert_eq!(
                app.world().resource::<Assets<ColorMaterial>>().get(&enemy_material).unwrap().color,
                public_enemy_color.unwrap().with_alpha(0.01),
                "a public Space Dock reveals the owner's Voronoi cell"
            );

            app.world_mut().resource_mut::<Map>().get_mut(enemy).army.remove(&Unit::space_dock());
            app.update();
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_secs_f32(TERRITORY_TRANSITION_SECONDS));
            app.update();
            assert_eq!(
                *app.world().get::<Visibility>(enemy_entity).unwrap(),
                Visibility::Hidden,
                "the cell disappears again when its only public ownership source is gone"
            );
            app.world_mut().resource_mut::<Time>().advance_by(Duration::ZERO);
        }

        app.world_mut().resource_mut::<Settings>().show_cells = false;
        app.update();
        let world = app.world_mut();
        assert!(world
            .query_filtered::<&Visibility, With<MapCmp>>()
            .iter(world)
            .all(|visibility| *visibility == Visibility::Hidden));
        app.world_mut().resource_mut::<Settings>().show_cells = true;
        app.update();
        assert_eq!(*app.world().get::<Visibility>(home_entity).unwrap(), Visibility::Inherited);

        let home_material =
            app.world().get::<MeshMaterial2d<ColorMaterial>>(home_entity).unwrap().0.clone();
        app.world_mut().resource_mut::<Map>().get_mut(home).controlled = None;
        app.update();
        assert_eq!(*app.world().get::<Visibility>(home_entity).unwrap(), Visibility::Inherited);

        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(TERRITORY_TRANSITION_SECONDS * 0.5));
        app.update();
        let fading_alpha = app
            .world()
            .resource::<Assets<ColorMaterial>>()
            .get(&home_material)
            .unwrap()
            .color
            .alpha();
        assert!(fading_alpha > 0.0 && fading_alpha < 0.01);
        assert_eq!(*app.world().get::<Visibility>(home_entity).unwrap(), Visibility::Inherited);

        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(TERRITORY_TRANSITION_SECONDS));
        app.update();
        assert_eq!(*app.world().get::<Visibility>(home_entity).unwrap(), Visibility::Hidden);
        assert_eq!(
            app.world()
                .resource::<Assets<ColorMaterial>>()
                .get(&home_material)
                .unwrap()
                .color
                .alpha(),
            0.0
        );
    }
}
