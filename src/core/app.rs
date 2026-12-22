//! Bevy application plugin and system scheduling.

use bevy::prelude::*;
use bevy_egui::{EguiPostUpdateSet, EguiPrimaryContextPass};
use strum::IntoEnumIterator;

use crate::core::assets::WorldAssets;
use crate::core::audio::*;
use crate::core::basis_texture::BasisTexturePlugin;
use crate::core::camera::{
    clamp_camera_to_worlds, move_camera, move_camera_keyboard, reset_camera, setup_camera,
    update_parallax,
};
use crate::core::combat::cinematic_ui::{
    advance_cinematic, cinematic_selected, draw_cinematic, exit_cinematic, setup_cinematic,
};
use crate::core::combat::playback::control_combat_playback;
use crate::core::combat::systems::{
    animate_combat, draw_combat_identity_tooltips, exit_combat, exit_combat_menu,
    restore_combat_camera, run_combat_animations, setup_combat, setup_combat_menu,
    shake_combat_camera, update_combat_formation, update_combat_stats, CombatCmp, CombatMenuCmp,
    SpawnShotMsg,
};
use crate::core::loading::{
    begin_gameplay_loading, finish_boot, finish_gameplay_loading, refresh_gameplay_projection,
    refresh_turn_draft, PublicStructureChangeMsg,
};
use crate::core::loading_screen::{
    advance_loading_screen, begin_loading_screen, dismiss_game_start_preview, draw_loading_screen,
    preload_loading_art, preview_game_start, reveal_loaded_screen, showing_game_start,
    LoadingScreen,
};
use crate::core::map::ambience::PlanetAmbiencePlugin;
use crate::core::map::battle::{BattleAftermathPlugin, BattleAftermathSet};
use crate::core::map::colonization::ColonizationPlugin;
use crate::core::map::details::MapDetailsPlugin;
use crate::core::map::detection::{
    animate_public_structure_changes, show_public_structure_changes, MissionDetectionPlugin,
};
use crate::core::map::interception::InterceptionAnimationPlugin;
use crate::core::map::model::{Map, MapCmp};
use crate::core::map::orbital_railgun::OrbitalRailgunAnimationPlugin;
use crate::core::map::systems::{
    animate_asteroid_belts, animate_map_ambience, animate_orbital_railguns, animate_phalanx_drones,
    animate_range_markers, animate_recyclers, animate_space_scenery, draw_map,
    ensure_asteroid_belt, hide_planet_details, position_home_crown, run_map_animations,
    sync_home_crown, update_ambient_comets, update_end_turn, update_jump_gate_links,
    update_planet_defenses, update_planet_info, update_trade_post_links, update_voronoi,
    AmbientCometSpawner,
};
use crate::core::map::terraforming::TerraformingAnimationPlugin;
use crate::core::menu::buttons::MenuCmp;
use crate::core::menu::systems::{
    begin_end_game_overlay, draw_game_overlay, draw_menu, exit_end_game, fit_menu_background,
    setup_menu, EndGameOverlayFade,
};
use crate::core::messages::MessageMsg;
use crate::core::mission_systems::{
    animate_jump_gate_missions, animate_mission_recalls, recall_protection,
    update_mission_hover_flag,
};
use crate::core::missions::{
    recall_mission, send_mission, update_mission_route_arrow, update_missions,
    MissionRecallAnimationMsg, RecallMissionMsg, RecallProtectionMsg, SendMissionMsg,
};
use crate::core::patrol_visuals::{animate_patrol_wakes, update_patrol_zones};
use crate::core::settings::Settings;
use crate::core::states::{AppState, AudioState, CombatState, GameState};
use crate::core::systems::{
    check_keys, check_keys_combat, check_keys_menu, check_preference_keys, on_resize_system,
    resume_gameplay_interactions, suspend_gameplay_interactions, testing_boost_keys,
};
use crate::core::turns::{
    check_turn_ended, clear_end_game_presentation, end_game_presentation_inactive,
    finish_end_game_presentation, start_turn, EndGamePresentation, StartTurnMsg,
};
use crate::core::ui::location_marker::{draw_location_marker, SpriteMarkerRing};
use crate::core::ui::minimap::{block_minimap_world_picking, draw_minimap, minimap_shown};
use crate::core::ui::systems::{add_ui_images, draw_ui, set_ui_style};
use crate::core::ui::utils::ImageIds;
use crate::core::utils::despawn;
use crate::multiplayer::client::MultiplayerClientPlugin;

/// Bevy plugin that assembles Stellarion gameplay, presentation, menus, and multiplayer systems.
pub struct GamePlugin;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
/// System set gated by the top-level in-game application state.
struct InGameSet;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
/// System set gated by both in-game and actively playing states.
struct InPlayingGameSet;

impl Plugin for GamePlugin {
    /// Registers this plugin's resources, messages, and ordered systems.
    fn build(&self, app: &mut App) {
        app.add_plugins(BasisTexturePlugin)
            // States
            .init_state::<AppState>()
            .init_state::<GameState>()
            .init_state::<CombatState>()
            .init_state::<AudioState>()
            // Messages
            .add_message::<PlayAudioMsg>()
            .add_message::<PauseAudioMsg>()
            .add_message::<StopAudioMsg>()
            .add_message::<MuteAudioMsg>()
            .add_message::<ChangeAudioMsg>()
            .add_message::<VolumeFeedbackMsg>()
            .add_message::<MessageMsg>()
            .add_message::<PublicStructureChangeMsg>()
            .add_message::<StartTurnMsg>()
            .add_message::<SendMissionMsg>()
            .add_message::<RecallMissionMsg>()
            .add_message::<RecallProtectionMsg>()
            .add_message::<MissionRecallAnimationMsg>()
            .add_message::<SpawnShotMsg>()
            // Resources
            .init_resource::<Settings>()
            .init_resource::<ImageIds>()
            .init_resource::<PlayingAudio>()
            .init_resource::<WorldAssets>()
            .init_resource::<LoadingScreen>()
            .init_resource::<AmbientCometSpawner>()
            .init_resource::<EndGamePresentation>()
            .init_resource::<EndGameOverlayFade>()
            .add_plugins(MultiplayerClientPlugin)
            .add_plugins(ColonizationPlugin)
            .add_plugins(BattleAftermathPlugin)
            .add_plugins(InterceptionAnimationPlugin)
            .add_plugins(OrbitalRailgunAnimationPlugin)
            .add_plugins(TerraformingAnimationPlugin)
            .add_plugins(MissionDetectionPlugin)
            .add_plugins(MapDetailsPlugin)
            .add_plugins(PlanetAmbiencePlugin)
            // Sets
            .configure_sets(First, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(PreUpdate, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(Update, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(EguiPrimaryContextPass, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(PostUpdate, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(Last, InGameSet.run_if(in_state(AppState::Game)))
            .configure_sets(
                First,
                InPlayingGameSet.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            .configure_sets(
                PreUpdate,
                InPlayingGameSet.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            .configure_sets(
                Update,
                InPlayingGameSet.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            .configure_sets(
                PostUpdate,
                InPlayingGameSet.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            .configure_sets(
                Last,
                InPlayingGameSet.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            // World-anchored UI must project the camera pose and zoom used by this frame's render.
            .configure_sets(
                PostUpdate,
                EguiPostUpdateSet::EndPass
                    .after(bevy::transform::TransformSystems::Propagate)
                    .after(bevy::camera::CameraUpdateSystems),
            )
            // Camera
            .add_systems(Startup, setup_camera)
            .add_systems(
                PreUpdate,
                block_minimap_world_picking
                    .in_set(bevy::picking::PickingSystems::Backend)
                    .in_set(InPlayingGameSet)
                    .run_if(minimap_shown)
                    .run_if(end_game_presentation_inactive),
            )
            .add_systems(
                Update,
                (move_camera, move_camera_keyboard, clamp_camera_to_worlds, update_parallax)
                    .chain()
                    .after(refresh_gameplay_projection)
                    .run_if(end_game_presentation_inactive)
                    .in_set(InPlayingGameSet),
            )
            // Audio
            .add_systems(OnEnter(GameState::Playing), play_music)
            .add_systems(
                PostUpdate,
                (
                    toggle_audio,
                    update_audio,
                    update_mission_hover_audio,
                    update_celestial_ambience_audio,
                    update_terraforming_audio,
                    mute_audio,
                    pause_audio,
                    stop_audio,
                    play_audio,
                    update_master_volume,
                )
                    .chain()
                    .after(EguiPostUpdateSet::EndPass)
                    .before(bevy_kira_audio::AudioSystemSet::PlayTypedChannels),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (draw_audio_controls, play_ui_audio)
                    .chain()
                    .after(draw_menu)
                    .after(draw_ui)
                    .after(draw_game_overlay),
            );

        // Menu
        for state in AppState::iter()
            .filter(|s| !matches!(s, AppState::Game | AppState::Boot | AppState::LoadingGame))
        {
            app.add_systems(OnEnter(state), setup_menu)
                .add_systems(OnExit(state), despawn::<MenuCmp>);
        }

        for state in [GameState::GameMenu, GameState::Settings, GameState::EndGame] {
            // Clear hover-driven visuals once before the normal map systems are suspended.
            app.add_systems(
                OnEnter(state),
                (
                    suspend_gameplay_interactions,
                    hide_planet_details,
                    update_missions,
                    update_mission_route_arrow,
                    update_mission_hover_flag,
                )
                    .chain()
                    .run_if(resource_exists::<Map>),
            );
        }

        app
            // Ui
            .add_systems(
                EguiPrimaryContextPass,
                (
                    set_ui_style,
                    draw_menu.run_if(
                        not(in_state(AppState::Game))
                            .and_then(not(in_state(AppState::Boot)))
                            .and_then(not(in_state(AppState::LoadingGame)))
                            .and_then(not(showing_game_start)),
                    ),
                )
                    .chain(),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (draw_ui, draw_game_overlay).chain().in_set(InGameSet),
            )
            .add_systems(
                EguiPrimaryContextPass,
                draw_location_marker
                    .after(draw_ui)
                    .run_if(end_game_presentation_inactive)
                    .run_if(in_state(GameState::Playing))
                    .in_set(InGameSet),
            )
            .add_systems(
                EguiPrimaryContextPass,
                draw_minimap
                    .before(draw_ui)
                    .run_if(minimap_shown)
                    .run_if(end_game_presentation_inactive)
                    .run_if(in_state(GameState::Playing))
                    .in_set(InGameSet),
            )
            .add_systems(OnExit(GameState::Playing), despawn::<SpriteMarkerRing>)
            .add_systems(
                Update,
                despawn::<SpriteMarkerRing>
                    .run_if(not(end_game_presentation_inactive))
                    .in_set(InGameSet),
            )
            // Deferred loading
            .add_systems(OnEnter(AppState::Boot), begin_loading_screen)
            .add_systems(OnEnter(AppState::MainMenu), preload_loading_art)
            .add_systems(OnEnter(AppState::LoadingGame), begin_loading_screen)
            .add_systems(OnExit(AppState::Boot), reveal_loaded_screen)
            .add_systems(OnExit(AppState::LoadingGame), reveal_loaded_screen)
            .add_systems(
                Update,
                advance_loading_screen.before(finish_boot).before(finish_gameplay_loading),
            )
            .add_systems(PostUpdate, dismiss_game_start_preview.before(EguiPostUpdateSet::EndPass))
            .add_systems(
                EguiPrimaryContextPass,
                (preview_game_start, draw_loading_screen)
                    .chain()
                    .after(draw_audio_controls)
                    .after(draw_ui),
            )
            .add_systems(Update, fit_menu_background)
            .add_systems(Update, finish_boot.run_if(in_state(AppState::Boot)))
            .add_systems(OnEnter(AppState::LoadingGame), begin_gameplay_loading)
            .add_systems(Update, finish_gameplay_loading.run_if(in_state(AppState::LoadingGame)))
            .add_systems(Update, refresh_gameplay_projection.in_set(InGameSet))
            .add_systems(
                Update,
                refresh_turn_draft.after(refresh_gameplay_projection).in_set(InGameSet),
            )
            .add_systems(OnExit(AppState::LoadingGame), add_ui_images)
            // Utilities
            .add_systems(
                Update,
                (
                    check_keys_menu.run_if(end_game_presentation_inactive),
                    check_preference_keys.run_if(in_state(AppState::Settings).or_else(
                        in_state(AppState::Game).and_then(not(in_state(GameState::EndGame))),
                    )),
                    check_keys.in_set(InPlayingGameSet),
                    check_keys_combat
                        .run_if(
                            in_state(GameState::CombatMenu).or_else(in_state(GameState::Combat)),
                        )
                        .in_set(InGameSet),
                ),
            )
            .add_systems(PostUpdate, on_resize_system.after(bevy::camera::CameraUpdateSystems))
            // In-game states
            .add_systems(OnEnter(AppState::Game), draw_map)
            .add_systems(OnEnter(GameState::Playing), resume_gameplay_interactions)
            .add_systems(First, start_turn.run_if(resource_exists::<Map>).in_set(InPlayingGameSet))
            .add_systems(
                Update,
                (
                    (
                        update_end_turn,
                        run_map_animations,
                        (
                            ensure_asteroid_belt.after(refresh_gameplay_projection),
                            animate_asteroid_belts,
                        )
                            .chain(),
                        animate_phalanx_drones,
                        animate_range_markers,
                        animate_recyclers
                            .after(update_planet_defenses)
                            .after(animate_asteroid_belts),
                        animate_map_ambience,
                        animate_space_scenery.after(update_parallax),
                        update_voronoi.after(animate_public_structure_changes),
                    )
                        .in_set(InGameSet),
                    (
                        update_planet_info,
                        update_planet_defenses
                            .after(show_public_structure_changes)
                            .before(bevy_tweening::AnimationSystem::AnimationUpdate),
                        animate_orbital_railguns.after(update_planet_defenses),
                        update_jump_gate_links.after(update_planet_defenses),
                        update_trade_post_links.after(update_planet_defenses),
                        update_ambient_comets,
                        send_mission,
                        recall_mission,
                        recall_protection,
                        update_missions
                            .after(BattleAftermathSet)
                            .after(send_mission)
                            .after(recall_mission)
                            .after(recall_protection),
                        animate_jump_gate_missions.after(update_missions),
                        update_patrol_zones.after(update_missions),
                        animate_patrol_wakes.after(update_missions),
                        animate_mission_recalls.after(update_missions).after(recall_mission),
                        update_mission_route_arrow.after(update_missions),
                        update_mission_hover_flag.after(update_missions),
                    )
                        .in_set(InPlayingGameSet),
                ),
            )
            .add_systems(
                PostUpdate,
                check_turn_ended.run_if(end_game_presentation_inactive).in_set(InGameSet),
            )
            .add_systems(
                PostUpdate,
                (sync_home_crown, position_home_crown)
                    .chain()
                    .after(bevy::sprite::update_text2d_layout)
                    .before(bevy::transform::TransformSystems::Propagate)
                    .in_set(InGameSet),
            )
            .add_systems(OnExit(AppState::Game), (despawn::<MapCmp>, reset_camera))
            .add_systems(OnEnter(GameState::CombatMenu), setup_combat_menu)
            .add_systems(
                OnExit(GameState::CombatMenu),
                (despawn::<CombatMenuCmp>, exit_combat_menu),
            )
            .add_systems(
                OnEnter(GameState::Combat),
                (
                    setup_combat.run_if(not(cinematic_selected)),
                    setup_cinematic.run_if(cinematic_selected),
                ),
            )
            .add_systems(
                Update,
                advance_cinematic
                    .after(check_keys_combat)
                    .in_set(InGameSet)
                    .run_if(in_state(GameState::Combat))
                    .run_if(cinematic_selected),
            )
            .add_systems(
                EguiPrimaryContextPass,
                draw_cinematic
                    .before(draw_ui)
                    .in_set(InGameSet)
                    .run_if(in_state(GameState::Combat))
                    .run_if(cinematic_selected),
            )
            .add_systems(
                EguiPrimaryContextPass,
                draw_combat_identity_tooltips
                    .before(draw_ui)
                    .in_set(InGameSet)
                    .run_if(in_state(GameState::Combat))
                    .run_if(not(cinematic_selected)),
            )
            .add_systems(
                Update,
                (
                    control_combat_playback,
                    update_combat_formation,
                    animate_combat,
                    run_combat_animations,
                    shake_combat_camera,
                    update_combat_stats,
                )
                    .chain()
                    .run_if(in_state(GameState::Combat))
                    .run_if(not(cinematic_selected)),
            )
            .add_systems(
                OnExit(GameState::Combat),
                (despawn::<CombatCmp>, restore_combat_camera, exit_combat, exit_cinematic),
            )
            .add_systems(
                Last,
                finish_end_game_presentation.run_if(in_state(GameState::Playing)).in_set(InGameSet),
            )
            .add_systems(
                OnEnter(GameState::EndGame),
                (clear_end_game_presentation, begin_end_game_overlay).chain(),
            )
            .add_systems(OnExit(GameState::EndGame), exit_end_game);

        app.add_systems(
            Update,
            testing_boost_keys
                .run_if(end_game_presentation_inactive)
                .in_set(InPlayingGameSet)
                .before(check_keys),
        );
    }
}
