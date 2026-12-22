use super::*;
use bevy::ecs::system::RunSystemOnce;
use bevy::state::{app::StatesPlugin, state::StateTransition};
use bevy_egui::{EguiContext, EguiUserTextures, PrimaryEguiContext};

use crate::core::constants::MIN_ZOOM;
use crate::core::simulation::{GameModel, GameRules};
use crate::core::systems::check_keys_menu;
use crate::core::turns::StartTurnMsg;
use crate::core::ui::location_marker::LocationMarkerTarget;
use crate::core::units::ships::Ship;
use crate::core::units::{Army, Unit};
use crate::multiplayer::client::MultiplayerRequest;

fn notification_test_app() -> (App, egui::Context) {
    let mut app = App::new();
    app.add_plugins(StatesPlugin)
        .insert_state(AppState::Game)
        .init_state::<GameState>()
        .init_resource::<Time>()
        .init_resource::<EguiUserTextures>()
        .init_resource::<UiState>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_message::<MessageMsg>()
        .add_message::<PlayAudioMsg>()
        .add_message::<StartTurnMsg>()
        .add_message::<MultiplayerRequest>()
        .add_plugins(MessagesPlugin);
    let mut context = EguiContext::default();
    let egui = context.get_mut().clone();
    app.world_mut().spawn((context, PrimaryEguiContext));
    app.world_mut().run_schedule(StateTransition);
    (app, egui)
}

fn notification_system_frame(app: &mut App, context: &egui::Context, size: egui::Vec2) -> String {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..default()
        },
        |_| app.world_mut().run_schedule(EguiPrimaryContextPass),
    );
    output.textures_delta.clear();
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn escape_hides_turn_toasts_until_gameplay_resumes() {
    for size in [egui::vec2(900.0, 700.0), egui::vec2(320.0, 480.0)] {
        let (mut app, context) = notification_test_app();
        app.world_mut().write_message(MessageMsg::info("Turn 1 started."));
        for _ in 0..3 {
            notification_system_frame(&mut app, &context, size);
        }
        assert!(notification_system_frame(&mut app, &context, size).contains("Turn 1 started."));
        app.world_mut().resource_mut::<bevy::prelude::Messages<PlayAudioMsg>>().clear();
        let remaining = app.world().resource::<Messages>().0[0].remaining_seconds;

        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.world_mut().run_system_once(check_keys_menu).unwrap();
        app.world_mut().run_schedule(StateTransition);
        assert_eq!(*app.world().resource::<State<GameState>>().get(), GameState::GameMenu);
        app.world_mut().write_message(MessageMsg::warning("Player disconnected."));
        app.world_mut().write_message(
            MessageMsg::error("Mission failed.").with_action(MessageAction::OpenMissionReports),
        );
        assert!(notification_system_frame(&mut app, &context, size).is_empty());
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs(20));

        for state in [GameState::GameMenu, GameState::Settings, GameState::EndGame] {
            app.world_mut().resource_mut::<NextState<GameState>>().set(state);
            app.world_mut().run_schedule(StateTransition);
            assert!(notification_system_frame(&mut app, &context, size).is_empty(), "{state:?}");
            assert_eq!(app.world().resource::<Messages>().0[0].remaining_seconds, remaining);
            assert!(app.world().resource::<bevy::prelude::Messages<PlayAudioMsg>>().is_empty());
        }

        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(16));
        app.world_mut().resource_mut::<NextState<GameState>>().set(GameState::Playing);
        app.world_mut().run_schedule(StateTransition);
        for _ in 0..3 {
            notification_system_frame(&mut app, &context, size);
        }
        let text = notification_system_frame(&mut app, &context, size);
        assert!(text.contains("Turn 1 started."));
        assert!(text.contains("Player disconnected."));
        assert!(text.contains("Mission failed."));
        assert_eq!(
            app.world_mut().resource_mut::<bevy::prelude::Messages<PlayAudioMsg>>().drain().count(),
            2
        );
    }
}

#[test]
fn leaving_game_clears_visible_and_unread_toasts_but_allows_new_menu_notices() {
    for game_state in [GameState::Playing, GameState::GameMenu, GameState::EndGame] {
        let (mut app, context) = notification_test_app();
        let size = egui::vec2(900.0, 700.0);
        app.world_mut().write_message(MessageMsg::info("Turn 1 started."));
        notification_system_frame(&mut app, &context, size);
        app.world_mut().resource_mut::<NextState<GameState>>().set(game_state);
        app.world_mut().run_schedule(StateTransition);
        app.world_mut().write_message(MessageMsg::warning("An unread gameplay notice."));
        app.world_mut().resource_mut::<bevy::prelude::Messages<PlayAudioMsg>>().clear();

        app.world_mut().resource_mut::<NextState<AppState>>().set(AppState::MainMenu);
        app.world_mut().resource_mut::<NextState<GameState>>().set(GameState::Playing);
        app.world_mut().run_schedule(StateTransition);
        for _ in 0..3 {
            assert!(notification_system_frame(&mut app, &context, size).is_empty());
        }
        assert!(app.world().resource::<Messages>().0.is_empty());
        assert!(app.world().resource::<bevy::prelude::Messages<PlayAudioMsg>>().is_empty());

        app.world_mut().write_message(MessageMsg::info("The host closed the lobby."));
        for _ in 0..3 {
            notification_system_frame(&mut app, &context, size);
        }
        let text = notification_system_frame(&mut app, &context, size);
        assert!(text.contains("The host closed the lobby."));
        assert!(!text.contains("Turn 1 started."));
        assert!(!text.contains("An unread gameplay notice."));

        app.world_mut().resource_mut::<NextState<AppState>>().set(AppState::LoadingGame);
        app.world_mut().run_schedule(StateTransition);
        assert!(notification_system_frame(&mut app, &context, size).is_empty());
        app.world_mut().resource_mut::<NextState<AppState>>().set(AppState::Game);
        app.world_mut().run_schedule(StateTransition);
        app.world_mut().write_message(MessageMsg::info("Turn 2 started."));
        for _ in 0..3 {
            notification_system_frame(&mut app, &context, size);
        }
        let text = notification_system_frame(&mut app, &context, size);
        assert!(text.contains("Turn 2 started."));
        assert!(!text.contains("The host closed the lobby."));
    }
}

#[test]
fn error_notifications_begin_with_a_capital_letter() {
    assert_eq!(MessageMsg::error("invalid command").message, "Invalid command");
    assert_eq!(MessageMsg::error("Already capitalized").message, "Already capitalized");
}

fn notification_frame(
    context: &egui::Context,
    messages: &Messages,
    screen: egui::Rect,
    events: Vec<egui::Event>,
) -> Vec<egui::Rect> {
    let scale = notification_scale(screen.size());
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..default()
        },
        |ui| {
            draw_notifications(ui.ctx(), messages, true, false);
        },
    );
    output.textures_delta.clear();
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.corner_radius == egui::CornerRadius::same(5) * scale =>
            {
                Some(rect.rect)
            },
            _ => None,
        })
        .collect()
}

fn notification_area_rect(context: &egui::Context) -> Option<egui::Rect> {
    let id = egui::Id::new("stellarion_notifications");
    let rect = context.memory(|memory| memory.area_rect(id))?;
    let transform = context
        .layer_transform_to_global(egui::LayerId::new(egui::Order::Tooltip, id))
        .unwrap_or(egui::emath::TSTransform::IDENTITY);
    Some(transform.mul_rect(rect))
}

#[test]
fn notifications_stack_separately_and_shrink_when_long_messages_expire() {
    let context = egui::Context::default();
    let long = "Battle at planet Ganymede ended in a draw; the attacking fleet is returning to its planet of origin.";
    for size in [egui::vec2(1600.0, 900.0), egui::vec2(320.0, 320.0), egui::vec2(360.0, 640.0)] {
        let scale = notification_scale(size);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut messages = Messages::default();
        messages.push(&MessageMsg::warning(long));
        messages.push(&MessageMsg::info("Turn 2 started."));
        for _ in 0..3 {
            notification_frame(&context, &messages, screen, vec![]);
        }
        let rects = notification_frame(&context, &messages, screen, vec![]);
        assert_eq!(rects.len(), 2);
        assert!(rects.iter().all(|rect| screen.contains_rect(*rect)));
        assert!(
            rects[1].top() >= rects[0].bottom() + NOTIFICATION_SPACING * scale - 0.2,
            "boxes must not overlap: {rects:?}"
        );
        assert!((rects[0].right() - rects[1].right()).abs() < 1.0);
        assert!(
            rects[1].width() < rects[0].width() * 0.6,
            "short toast inherited long toast width: {rects:?}"
        );
        if size.x <= MAX_NOTIFICATION_WIDTH + 50.0 {
            assert!(rects[1].height() < rects[0].height());
        } else {
            assert!(rects[1].height() <= rects[0].height());
        }

        messages.0.pop_front();
        for _ in 0..3 {
            notification_frame(&context, &messages, screen, vec![]);
        }
        let compact = notification_frame(&context, &messages, screen, vec![]);
        assert_eq!(compact.len(), 1);
        let expected_top = (DEFAULT_NOTIFICATION_TOP * scale)
            .max(resource_bar_bottom(size) + RESOURCE_BAR_NOTIFICATION_GAP * scale);
        assert!((compact[0].top() - expected_top).abs() < 1.0);
        assert!(
            compact[0].top()
                >= resource_bar_bottom(size) + RESOURCE_BAR_NOTIFICATION_GAP * scale - 1.0,
            "toast overlaps the resource panel: {compact:?}"
        );
        assert!((compact[0].width() - rects[1].width()).abs() < 1.0);
        let area = notification_area_rect(&context).unwrap();
        assert!(
            (area.width() - compact[0].width()).abs() < 1.0,
            "expired toast left a fixed-width area"
        );
        assert!((area.height() - compact[0].height()).abs() < 1.0);
    }
}

#[test]
fn notification_can_override_the_default_display_lifetime() {
    let mut messages = Messages::default();
    messages.push(
        &MessageMsg::info("The host closed the lobby.")
            .with_duration(std::time::Duration::from_secs(2)),
    );

    assert_eq!(messages.0.front().unwrap().remaining_seconds, 2.0);
}

#[test]
fn notification_stack_does_not_scroll_with_the_mouse_wheel() {
    let context = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 320.0));
    let mut messages = Messages::default();
    for _ in 0..6 {
        messages.push(&MessageMsg::info("A long battle report from Ganymede. The attacking fleet is returning to its planet of origin."));
    }
    for _ in 0..3 {
        notification_frame(&context, &messages, screen, vec![]);
    }
    let before = notification_frame(&context, &messages, screen, vec![]);
    let pos = before[0].center();
    notification_frame(
        &context,
        &messages,
        screen,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -100.0),
                phase: egui::TouchPhase::Move,
                modifiers: default(),
            },
        ],
    );
    let after = notification_frame(&context, &messages, screen, vec![]);
    assert_eq!(before, after, "toast positions must not be controlled by a scroll container");
}

#[test]
fn colony_toast_is_clickable_and_fits_small_viewports() {
    for size in [egui::vec2(1600.0, 900.0), egui::vec2(360.0, 640.0), egui::vec2(320.0, 320.0)] {
        let context = egui::Context::default();
        let mut messages = Messages::default();
        messages.push(
            &MessageMsg::info("Colony established in Ganymede.")
                .with_action(MessageAction::FocusColony(7)),
        );
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let frame = |events| {
            let mut clicked = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..default()
                },
                |ui| clicked = draw_notifications(ui.ctx(), &messages, true, false),
            );
            output.textures_delta.clear();
            clicked
        };
        frame(vec![]);
        frame(vec![]);
        let rect = notification_area_rect(&context).unwrap();
        assert!(screen.contains_rect(rect), "notification is clipped at {size:?}: {rect:?}");
        let pos = rect.center();
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: default(),
            },
        ]);
        let clicked = frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: default(),
        }]);
        assert_eq!(clicked, Some((0, MessageAction::FocusColony(7))), "{size:?}");
    }
}

#[test]
fn toasts_are_hidden_and_paused_during_combat_selection_and_animation() {
    for game_state in [GameState::CombatMenu, GameState::Combat] {
        let hidden_for_combat = notifications_hidden_by_game_state(true, Some(game_state));
        assert!(hidden_for_combat);
        let context = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut messages = Messages::default();
        messages.push(
            &MessageMsg::info("Battle won at planet Ganymede.")
                .with_action(MessageAction::OpenMissionReport(42)),
        );
        let mut clicked = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..default()
            },
            |ui| clicked = draw_notifications(ui.ctx(), &messages, false, hidden_for_combat),
        );
        output.textures_delta.clear();

        assert_eq!(clicked, None, "toast opened during {game_state:?}");
        assert!(
            context
                .memory(|memory| memory.area_rect(egui::Id::new("stellarion_notifications")))
                .is_none(),
            "toast was drawn during {game_state:?}"
        );

        let remaining = messages.0[0].remaining_seconds;
        assert!(advance_message_lifetime(&mut messages.0[0], 1.0, true));
        assert_eq!(
            messages.0[0].remaining_seconds, remaining,
            "toast expired during {game_state:?}"
        );
        assert!(advance_message_lifetime(&mut messages.0[0], 1.0, false));
        assert_eq!(messages.0[0].remaining_seconds, remaining - 1.0);
    }
}

#[test]
fn spy_toast_click_opens_the_requested_mission_report() {
    let context = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 640.0));
    let mut messages = Messages::default();
    messages.push(
        &MessageMsg::info("Spy mission successful at planet Ganymede.")
            .with_action(MessageAction::OpenMissionReport(42)),
    );
    let frame = |events| {
        let mut clicked = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..default()
            },
            |ui| clicked = draw_notifications(ui.ctx(), &messages, true, false),
        );
        output.textures_delta.clear();
        clicked
    };
    frame(vec![]);
    frame(vec![]);
    let rect = notification_area_rect(&context).unwrap();
    let pos = rect.center();
    frame(vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: default(),
        },
    ]);
    let clicked = frame(vec![egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: default(),
    }]);
    assert_eq!(clicked, Some((0, MessageAction::OpenMissionReport(42))));

    let mut state = UiState {
        planet_selected: Some(7),
        combat_report: Some(3),
        ..default()
    };
    open_mission_reports(&mut state, Some(42));
    assert_eq!(state.planet_selected, None);
    assert!(state.mission);
    assert_eq!(state.mission_tab, MissionTab::MissionReports);
    assert_eq!(state.mission_report, Some(42));
    assert_eq!(state.combat_report, None);
}

#[test]
fn colony_toast_selects_and_centers_using_the_planet_click_path() {
    let mut model = GameModel::new([8; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = &model.players[0];
    let planet = player.home_planet;
    let mut state = UiState {
        mission: true,
        combat_report: Some(3),
        ..default()
    };
    assert!(focus_colony(planet, &model.map, player, &mut state));
    assert_eq!(state.planet_selected, Some(planet));
    assert!(state.to_selected);
    assert!(!state.mission);
    assert_eq!(state.combat_report, None);
    assert_eq!(state.mission_info.origin, planet);

    state.to_selected = false;
    assert!(!focus_colony(usize::MAX, &model.map, player, &mut state));
    assert!(!state.to_selected);
    model.map.get_mut(planet).owned = Some(model.players[1].id);
    assert!(!focus_colony(planet, &model.map, player, &mut state));
    assert!(!state.to_selected, "a stale notification must not navigate to a lost colony");
    model.map.get_mut(planet).owned = Some(player.id);
    model.map.get_mut(planet).is_destroyed = true;
    assert!(!focus_colony(planet, &model.map, player, &mut state));
    assert!(!state.to_selected);
}

#[test]
fn return_toast_opens_the_reports_panel_without_selecting_a_hidden_report() {
    let mut state = UiState {
        planet_selected: Some(4),
        mission_report: Some(17),
        combat_report: Some(9),
        ..default()
    };

    open_mission_reports(&mut state, None);

    assert_eq!(state.planet_selected, None);
    assert!(state.mission);
    assert_eq!(state.mission_tab, MissionTab::MissionReports);
    assert_eq!(state.mission_report, Some(17), "the last visible report remains selected");
    assert_eq!(state.combat_report, None);
}

#[test]
fn space_dock_notification_fits_on_one_line_at_normal_game_width() {
    let context = egui::Context::default();
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(18.0, egui::FontFamily::Proportional),
        );
    });
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0));
    let mut messages = Messages::default();
    messages.push(&MessageMsg::info("A Space Dock has been built on planet Darian."));
    for _ in 0..3 {
        notification_frame(&context, &messages, screen, vec![]);
    }
    let dock = notification_frame(&context, &messages, screen, vec![])[0];

    let mut short = Messages::default();
    short.push(&MessageMsg::info("Turn 2 started."));
    for _ in 0..3 {
        notification_frame(&context, &short, screen, vec![]);
    }
    let single_line = notification_frame(&context, &short, screen, vec![])[0];

    assert_eq!(dock.height(), single_line.height());
    assert!(dock.width() > 360.0);
    let scale = notification_scale(screen.size());
    assert!(dock.width() <= MAX_NOTIFICATION_WIDTH * scale);
}

#[test]
fn deep_space_notification_fits_on_one_line_at_normal_game_width() {
    let context = egui::Context::default();
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(18.0, egui::FontFamily::Proportional),
        );
    });
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let mut encounter = Messages::default();
    encounter.push(&MessageMsg::info("Mission successful during a deep-space encounter."));
    for _ in 0..3 {
        notification_frame(&context, &encounter, screen, vec![]);
    }
    let encounter = notification_frame(&context, &encounter, screen, vec![])[0];

    let mut short = Messages::default();
    short.push(&MessageMsg::info("Turn 2 started."));
    for _ in 0..3 {
        notification_frame(&context, &short, screen, vec![]);
    }
    let single_line = notification_frame(&context, &short, screen, vec![])[0];

    assert_eq!(encounter.height(), single_line.height());
}

#[test]
fn public_world_toast_centers_planets_and_moons_without_opening_hidden_information() {
    let mut model = GameModel::new([9; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let player = &model.players[0];
    let planet = model.players[1].home_planet;
    let moon = model.map.planets.iter().find(|world| world.is_moon()).unwrap().id;
    for world in [planet, moon] {
        let mut state = UiState {
            planet_selected: Some(player.home_planet),
            mission: true,
            combat_report: Some(3),
            ..default()
        };

        assert!(focus_planet(world, &model.map, &mut state));
        assert_eq!(state.planet_selected, None);
        assert_eq!(state.focus_planet, Some(world));
        assert!(state.to_selected);
        assert!(!state.mission);
        assert_eq!(state.combat_report, None);
    }

    let mut state = UiState {
        to_selected: false,
        ..default()
    };
    assert!(!focus_planet(usize::MAX, &model.map, &mut state));
    assert!(!state.to_selected);
    model.map.get_mut(planet).is_destroyed = true;
    assert!(!focus_planet(planet, &model.map, &mut state));
}

#[test]
fn clicking_a_construction_toast_focuses_its_planet_and_marks_the_named_structure() {
    for structure in [PublicStructure::SpaceDock, PublicStructure::OrbitalRailgun] {
        let (mut app, context) = notification_test_app();
        let mut map = Map::new(2, 0);
        let planet = map.planets[0].id;
        map.get_mut(planet).army.insert(structure.unit(), 1);
        app.insert_resource(map);
        let toast = MessageMsg::info("A structure has been built.")
            .with_action(MessageAction::FocusStructure(planet, structure));
        app.world_mut().write_message(toast.clone());
        let size = egui::vec2(1280.0, 720.0);
        for _ in 0..3 {
            notification_system_frame(&mut app, &context, size);
        }
        let pos = notification_area_rect(&context).unwrap().center();
        for pressed in [true, false] {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..default()
                },
                |_| app.world_mut().run_schedule(EguiPrimaryContextPass),
            );
            output.textures_delta.clear();
        }
        let state = app.world().resource::<UiState>();
        assert_eq!(state.focus_planet, Some(planet));
        assert!(state.to_selected);
        assert_eq!(state.planet_selected, None);
        assert_eq!(
            state.location_marker.as_ref().unwrap().target,
            LocationMarkerTarget::Structure(planet, structure),
        );
        assert!(app.world().resource::<Messages>().0.is_empty());

        app.world_mut().resource_mut::<Map>().get_mut(planet).army.remove(&structure.unit());
        app.world_mut().write_message(toast);
        assert!(!notification_system_frame(&mut app, &context, size).contains("has been built"));
        assert!(app.world().resource::<Messages>().0.is_empty());
    }
}

#[test]
fn revoked_protection_toast_opens_a_home_destination_draft_until_fleet_leaves() {
    let mut model = GameModel::new([11; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let local = model.players[0].id;
    let home = model.players[0].home_planet;
    let protected = model.players[1].home_planet;
    let controller = model.players[1].id;
    model.players[0].protection_intel.insert(protected, controller);
    let fighter = Unit::Ship(Ship::LightFighter);
    model.map.get_mut(protected).army.dock_protector(local, Army::from([(fighter, 2)]));
    let player = &model.players[0];
    let planet = model.map.get(protected);
    assert!(revoked_protection_fleet(planet, player));

    let mut state = UiState::default();
    assert!(open_revoked_protection_mission(protected, &model.map, player, &mut state));
    assert_eq!(state.focus_planet, Some(protected));
    assert!(state.to_selected);
    assert!(state.mission);
    assert_eq!(state.mission_tab, MissionTab::NewMission);
    assert_eq!((state.mission_info.origin, state.mission_info.destination), (protected, home));
    assert_eq!(state.mission_info.objective, Icon::Deploy);

    model.map.get_mut(protected).army.remove_protector(local);
    assert!(!revoked_protection_fleet(model.map.get(protected), &model.players[0]));
    assert!(!open_revoked_protection_mission(protected, &model.map, &model.players[0], &mut state));
}

#[test]
fn railgun_toast_focuses_and_fully_zooms_out_even_when_the_target_was_destroyed() {
    let mut model = GameModel::new([10; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let target = model
        .map
        .planets
        .iter()
        .find(|planet| planet.is_moon())
        .map(|planet| planet.id)
        .expect("the generated map should contain a moon");
    model.map.get_mut(target).is_destroyed = true;
    let mut state = UiState {
        planet_selected: Some(model.players[0].home_planet),
        mission: true,
        combat_report: Some(3),
        ..default()
    };

    assert!(focus_railgun_target(target, &model.map, &mut state));
    assert_eq!(state.planet_selected, None);
    assert_eq!(state.focus_planet, Some(target));
    assert_eq!(state.focus_zoom, Some(MAX_ZOOM));
    assert!(state.to_selected);
    assert!(!state.mission);
    assert_eq!(state.combat_report, None);
}

#[test]
fn planet_destruction_toast_focuses_only_a_destroyed_world() {
    let mut model = GameModel::new([11; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let target = model.players[1].home_planet;
    let intact = model.players[0].home_planet;
    model.map.get_mut(target).destroy();
    let mut state = UiState {
        planet_selected: Some(intact),
        mission: true,
        combat_report: Some(3),
        ..default()
    };

    assert!(focus_destroyed_planet(target, &model.map, &mut state));
    assert_eq!(state.planet_selected, None);
    assert_eq!(state.focus_planet, Some(target));
    assert_eq!(state.focus_zoom, Some(MAX_ZOOM));
    assert!(state.to_selected);
    assert!(!state.mission);
    assert_eq!(state.combat_report, None);
    assert!(!focus_destroyed_planet(intact, &model.map, &mut state));
    assert!(!focus_destroyed_planet(usize::MAX, &model.map, &mut state));
}

#[test]
fn terraforming_completion_toast_focuses_a_closeup() {
    let mut model = GameModel::new([12; 32], GameRules::default()).unwrap();
    model.start().unwrap();
    let target = model.players[0].home_planet;
    let mut state = UiState {
        mission: true,
        combat_report: Some(3),
        ..default()
    };
    assert!(focus_terraformed_planet(target, &model.map, &mut state));
    assert_eq!(state.focus_planet, Some(target));
    assert_eq!(state.focus_zoom, Some(MIN_ZOOM));
    assert!(state.to_selected);
    assert!(!state.mission);
    assert!(state.combat_report.is_none());
    model.map.get_mut(target).destroy();
    assert!(!focus_terraformed_planet(target, &model.map, &mut state));
}

#[test]
fn space_encounter_toast_uses_a_close_but_not_maximum_zoom() {
    let mission_id = 17;
    let position = Vec2::new(125.0, -80.0);
    let missions = Missions(vec![Mission {
        id: mission_id,
        position,
        ..default()
    }]);
    let player = Player::new(1, 0);
    let mut state = UiState {
        planet_selected: Some(4),
        focus_planet: Some(5),
        mission: true,
        combat_report: Some(3),
        ..default()
    };

    assert!(focus_space_encounter(mission_id, Some(&missions), &player, &mut state));
    assert_eq!(state.planet_selected, None);
    assert_eq!(state.focus_planet, None);
    assert_eq!(state.focus_position, Some(position));
    assert_eq!(state.focus_zoom, Some(SPACE_ENCOUNTER_FOCUS_ZOOM));
    let zoom = state.focus_zoom.unwrap();
    assert!(zoom > MIN_ZOOM);
    assert!(zoom < MAX_ZOOM);
    assert!(state.to_selected);
    assert!(!state.mission);
    assert_eq!(state.combat_report, None);
}

#[test]
fn enemy_detection_toast_opens_the_enemy_missions_panel() {
    let mut state = UiState {
        planet_selected: Some(4),
        mission_tab: MissionTab::MissionReports,
        combat_report: Some(9),
        ..default()
    };

    open_enemy_missions(&mut state);

    assert_eq!(state.planet_selected, None);
    assert!(state.mission);
    assert_eq!(state.mission_tab, MissionTab::EnemyMissions);
    assert_eq!(state.combat_report, None);
}
