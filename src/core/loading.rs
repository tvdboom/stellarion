//! Bridges deferred asset completion and canonical multiplayer state into Bevy resources.

use std::time::Duration;

use bevy::prelude::*;

use crate::core::assets::{GameplayAssetState, WorldAssets, GAMEPLAY_ASSET_LOAD_FAILURE};
use crate::core::camera::MainCamera;
use crate::core::combat::report::MissionReport;
use crate::core::identity::PlayerId;
use crate::core::loading_screen::LoadingScreen;
use crate::core::map::model::Map;
use crate::core::map::orbital_railgun::OrbitalStrikes;
use crate::core::map::planet::PlanetId;
use crate::core::map::systems::PublicStructure;
use crate::core::map::terraforming::REVEAL_TOAST_SECONDS;
use crate::core::messages::{MessageAction, MessageMsg};
use crate::core::missions::Missions;
use crate::core::settings::Settings;
use crate::core::simulation::{GameModel, MatchStatus};
use crate::core::states::{AppState, GameState};
use crate::core::turns::{filter_missions, PublicPlanetDestructions, StartTurnMsg};
use crate::core::ui::systems::UiState;
use crate::core::units::{Amount, Unit};
use crate::multiplayer::client::{
    ConnectionStatus, MultiplayerSession, PendingTurnCommands, RefreshGameplayProjection,
    RefreshTurnDraft,
};
use crate::multiplayer::model::GameMembership;
use crate::utils::NameFromEnum;

impl PublicStructure {
    fn label(self) -> &'static str {
        match self {
            Self::SpaceDock => "Space Dock",
            Self::OrbitalRailgun => "Orbital Railgun",
        }
    }

    fn article(self) -> &'static str {
        match self {
            Self::SpaceDock => "A",
            Self::OrbitalRailgun => "An",
        }
    }
}

/// Whether a public structure has appeared or been lost since the prior turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublicStructureChange {
    Built,
    Destroyed,
}

/// Announces a public strategic-structure change to map presentation systems.
#[derive(Message, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PublicStructureChangeMsg {
    pub(crate) planet: PlanetId,
    pub(crate) structure: PublicStructure,
    pub(crate) change: PublicStructureChange,
    pub(crate) owner: PlayerId,
}

/// Leaves boot only after anonymous authentication and the minimal menu group are ready.
pub fn finish_boot(
    server: Res<AssetServer>,
    assets: Res<WorldAssets>,
    session: Res<MultiplayerSession>,
    mut screen: ResMut<LoadingScreen>,
    mut next_state: ResMut<NextState<AppState>>,
) {
    if screen.boot_error.is_none() {
        screen.boot_error = assets.menu_error(&server);
    }
    if session.connection != ConnectionStatus::Initializing
        && assets.menu_ready(&server)
        && screen.finish()
    {
        next_state.set(AppState::MainMenu);
    }
}

/// Requests the world/unit/effect/audio groups on entry to the explicit loading state.
pub fn begin_gameplay_loading(
    server: Res<AssetServer>,
    mut assets: ResMut<WorldAssets>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
) {
    assets.begin_gameplay_loading(&server, &mut layouts);
}

/// Installs the selected player's ECS projection after every gameplay asset is ready.
pub fn finish_gameplay_loading(
    mut commands: Commands,
    server: Res<AssetServer>,
    mut assets: ResMut<WorldAssets>,
    mut screen: ResMut<LoadingScreen>,
    mut session: ResMut<MultiplayerSession>,
    mut pending: ResMut<PendingTurnCommands>,
    mut settings: ResMut<Settings>,
    mut next_app_state: ResMut<NextState<AppState>>,
    mut next_game_state: ResMut<NextState<GameState>>,
    mut start_turn: MessageWriter<StartTurnMsg>,
) {
    match assets.refresh_gameplay_state(&server) {
        GameplayAssetState::Ready => {},
        GameplayAssetState::Failed => {
            if session.menu_error.is_none() {
                let failure = assets.gameplay_error().unwrap_or(GAMEPLAY_ASSET_LOAD_FAILURE);
                let recovery = if cfg!(debug_assertions) {
                    "Run `just assets` and restart Stellarion."
                } else {
                    "Reinstall the game or restore its runtime assets, then restart Stellarion."
                };
                session.menu_error = Some(format!("{failure} {recovery}"));
            }
            return;
        },
        GameplayAssetState::Deferred | GameplayAssetState::Loading => return,
    }
    if session.active_game.is_none() || session.membership.is_none() || !screen.finish() {
        return;
    }
    if install_gameplay_projection(
        &mut commands,
        &session,
        &mut pending,
        &mut settings,
        &mut next_game_state,
        &mut start_turn,
        true,
        true,
        true,
        Vec::new(),
    ) {
        next_app_state.set(AppState::Game);
    }
}

/// Restores current-turn public project announcements when joining or resuming a game.
pub(crate) fn announce_initial_terraforming(
    session: Res<MultiplayerSession>,
    mut messages: MessageWriter<MessageMsg>,
) {
    if let (Some(record), Some(member)) = (&session.active_game, &session.membership) {
        for notification in
            terraforming_notifications(None, &record.persisted.state, member.player_id)
        {
            messages.write(notification);
        }
    }
}

/// Replaces an already-visible turn projection without leaving the gameplay state.
pub fn refresh_gameplay_projection(
    mut refresh: MessageReader<RefreshGameplayProjection>,
    mut commands: Commands,
    session: Res<MultiplayerSession>,
    previous_map: Option<Res<Map>>,
    mut pending: ResMut<PendingTurnCommands>,
    mut settings: ResMut<Settings>,
    mut next_game_state: ResMut<NextState<GameState>>,
    mut start_turn: MessageWriter<StartTurnMsg>,
    mut messages: MessageWriter<MessageMsg>,
    mut structure_changes: MessageWriter<PublicStructureChangeMsg>,
    mut camera: Query<&mut Transform, With<MainCamera>>,
) {
    let mut refresh_kind = None;
    let mut center_home_world = false;
    for request in refresh.read() {
        center_home_world |= match request {
            RefreshGameplayProjection::CanonicalTurn => false,
            #[cfg(debug_assertions)]
            RefreshGameplayProjection::PracticePlayer {
                ..
            } => true,
        };
        if matches!(request, RefreshGameplayProjection::CanonicalTurn) || refresh_kind.is_none() {
            refresh_kind = Some(*request);
        }
    }
    let Some(refresh_kind) = refresh_kind else {
        return;
    };
    let present_turn = match refresh_kind {
        RefreshGameplayProjection::CanonicalTurn => true,
        #[cfg(debug_assertions)]
        RefreshGameplayProjection::PracticePlayer {
            present_turn,
        } => present_turn,
    };
    let previous_turn = settings.turn as u64;
    let destroyed_planets = if present_turn {
        session.active_game.as_ref().map_or_else(Vec::new, |record| {
            newly_destroyed_planets(previous_map.as_deref(), &record.persisted.state, previous_turn)
        })
    } else {
        Vec::new()
    };
    let combat_destructions = session.active_game.as_ref().map_or_else(Vec::new, |record| {
        combat_planet_destructions(&record.persisted.state, &destroyed_planets)
    });
    let public_destruction_notifications =
        session.active_game.as_ref().map_or_else(Vec::new, |record| {
            planet_destruction_notifications(&record.persisted.state, &combat_destructions)
        });
    let structure_notifications = if present_turn {
        session.active_game.as_ref().zip(session.membership.as_ref()).map_or_else(
            Vec::new,
            |(record, membership)| {
                public_structure_notifications(
                    previous_map.as_deref(),
                    &record.persisted.state,
                    membership.player_id,
                )
            },
        )
    } else {
        Vec::new()
    };
    let railgun_notifications = if present_turn {
        session.active_game.as_ref().map_or_else(Vec::new, |record| {
            orbital_strike_notifications(
                previous_map.as_deref(),
                &record.persisted.state,
                previous_turn,
            )
        })
    } else {
        Vec::new()
    };
    let elimination_notifications = if present_turn {
        session.active_game.as_ref().zip(session.membership.as_ref()).map_or_else(
            Vec::new,
            |(record, membership)| {
                player_elimination_notifications(
                    previous_map.as_deref(),
                    &record.persisted.state,
                    &record.members,
                    membership.player_id,
                )
            },
        )
    } else {
        Vec::new()
    };
    let terraforming_notifications = if present_turn {
        session.active_game.as_ref().zip(session.membership.as_ref()).map_or_else(
            Vec::new,
            |(record, member)| {
                if matches!(refresh_kind, RefreshGameplayProjection::CanonicalTurn)
                    && record.persisted.state.turn <= previous_turn
                {
                    Vec::new()
                } else {
                    terraforming_notifications(
                        previous_map.as_deref(),
                        &record.persisted.state,
                        member.player_id,
                    )
                }
            },
        )
    } else {
        Vec::new()
    };
    if install_gameplay_projection(
        &mut commands,
        &session,
        &mut pending,
        &mut settings,
        &mut next_game_state,
        &mut start_turn,
        !present_turn,
        !present_turn,
        present_turn,
        combat_destructions,
    ) {
        if center_home_world {
            let home = session.active_game.as_ref().zip(session.membership.as_ref()).and_then(
                |(record, membership)| {
                    let model = &record.persisted.state;
                    let player = model.player(membership.player_id).ok()?;
                    model.map.try_get(player.home_planet)
                },
            );
            if let (Some(home), Ok(mut camera)) = (home, camera.single_mut()) {
                // Center immediately: first-view turn presentation clears UiState camera focus.
                camera.translation.x = home.position.x;
                camera.translation.y = home.position.y;
            }
        }
        for notification in elimination_notifications {
            messages.write(notification);
        }
        for notification in railgun_notifications {
            messages.write(notification);
        }
        for notification in terraforming_notifications {
            messages.write(notification);
        }
        for notification in public_destruction_notifications {
            messages.write(notification);
        }
        for (change, notification) in structure_notifications {
            messages.write(notification);
            structure_changes.write(change);
        }
    }
}

/// Announces resolved projects from the canonical snapshot, never private draft orders.
fn terraforming_notifications(
    previous: Option<&Map>,
    current: &GameModel,
    player_id: PlayerId,
) -> Vec<MessageMsg> {
    let mut notifications = Vec::new();
    for planet in &current.map.planets {
        if let Some(project) = planet
            .terraforming
            .filter(|project| project.ordered_turn.saturating_add(1) == current.turn)
        {
            if project.owner != player_id {
                notifications.push(
                    MessageMsg::info(format!("Planet {} is being terraformed.", planet.name))
                        .with_action(MessageAction::FocusPlanet(planet.id)),
                );
            }
        }
        if let Some(completion) =
            planet.terraforming_completion.filter(|completion| completion.turn == current.turn)
        {
            if completion.owner == player_id {
                notifications.push(
                    MessageMsg::info(format!(
                        "Planet {} has been terraformed to {}.",
                        planet.name,
                        planet.kind.to_name()
                    ))
                    .with_action(MessageAction::FocusTerraformedPlanet(planet.id))
                    .with_duration(Duration::from_secs(REVEAL_TOAST_SECONDS)),
                );
            }
        } else if planet.terraforming.is_none()
            && previous
                .and_then(|map| map.try_get(planet.id))
                .and_then(|prior| prior.terraforming)
                .is_some_and(|project| {
                    project.owner == player_id
                        && project.ordered_turn < current.turn.saturating_sub(1)
                })
        {
            notifications.push(MessageMsg::warning(format!(
                "Terraforming on planet {} has stopped.",
                planet.name
            )));
        }
    }
    notifications
}

/// Announces opponents who lost their home world during an otherwise continuing match.
fn player_elimination_notifications(
    previous: Option<&Map>,
    current: &GameModel,
    members: &[GameMembership],
    local_player_id: PlayerId,
) -> Vec<MessageMsg> {
    let Some(previous) = previous
        .filter(|_| current.status == MatchStatus::Active && current.rules.player_count > 2)
    else {
        return Vec::new();
    };

    current
        .players
        .iter()
        .filter(|player| player.id != local_player_id && player.spectator)
        .filter(|player| {
            previous.try_get(player.home_planet).is_some_and(|home| home.owned == Some(player.id))
        })
        .filter_map(|player| {
            members.iter().find(|member| member.player_id == player.id).map(|member| {
                MessageMsg::warning(format!("{} has been eliminated.", member.display_name))
            })
        })
        .collect()
}

/// Warns every player about a newly resolved Railgun attack without revealing its outcome.
fn orbital_strike_notifications(
    previous: Option<&Map>,
    current: &GameModel,
    previously_displayed_turn: u64,
) -> Vec<MessageMsg> {
    if previous.is_none() || current.turn <= previously_displayed_turn {
        return Vec::new();
    }
    current
        .orbital_strikes
        .iter()
        .filter(|strike| strike.turn == current.turn)
        .filter_map(|strike| {
            let target = current.map.try_get(strike.target)?;
            let world = if target.is_moon() {
                "Moon"
            } else {
                "Planet"
            };
            Some(
                MessageMsg::warning(format!(
                    "{world} {} is being attacked by an Orbital Railgun.",
                    target.name
                ))
                .with_action(MessageAction::FocusRailgunTarget(target.id)),
            )
        })
        .collect()
}

/// Finds every world newly destroyed in the canonical turn being installed.
fn newly_destroyed_planets(
    previous: Option<&Map>,
    current: &GameModel,
    previously_displayed_turn: u64,
) -> Vec<PlanetId> {
    let Some(previous) = previous.filter(|_| current.turn > previously_displayed_turn) else {
        return Vec::new();
    };
    current
        .map
        .planets
        .iter()
        .filter(|planet| {
            planet.is_destroyed
                && previous.try_get(planet.id).is_some_and(|prior| !prior.is_destroyed)
        })
        .map(|planet| planet.id)
        .collect()
}

/// Creates the same public, focusable destruction toast for every local player.
fn planet_destruction_notifications(
    current: &GameModel,
    destroyed_planets: &[PlanetId],
) -> Vec<MessageMsg> {
    destroyed_planets
        .iter()
        .filter_map(|planet_id| current.map.try_get(*planet_id))
        .map(|planet| {
            MessageMsg::warning(format!("Planet {} has been destroyed.", planet.name))
                .with_action(MessageAction::FocusDestroyedPlanet(planet.id))
        })
        .collect()
}

/// Leaves Railgun targets to the synchronized strike effect and returns combat destructions.
fn combat_planet_destructions(
    current: &GameModel,
    destroyed_planets: &[PlanetId],
) -> Vec<PlanetId> {
    destroyed_planets
        .iter()
        .copied()
        .filter(|planet_id| {
            !current.orbital_strikes.iter().any(|strike| {
                strike.turn == current.turn && strike.destroyed && strike.target == *planet_id
            })
        })
        .collect()
}

fn battle_that_destroyed(
    model: &GameModel,
    planet: PlanetId,
    unit: Unit,
) -> Option<&MissionReport> {
    model.players.iter().flat_map(|player| &player.reports).find(|report| {
        usize::try_from(model.turn).is_ok_and(|turn| report.turn == turn)
            && report.mission.destination == planet
            && report.combat_report.is_some()
            && report.planet.army.combined_amount(&unit) > 0
            && report.surviving_defender.combined_amount(&unit) == 0
    })
}

/// Announces public structures that appeared, or were destroyed in battle, this turn.
fn public_structure_notifications(
    previous: Option<&Map>,
    current: &GameModel,
    local_player_id: PlayerId,
) -> Vec<(PublicStructureChangeMsg, MessageMsg)> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    current
        .map
        .planets
        .iter()
        .filter_map(|planet| previous.try_get(planet.id).map(|prior| (planet, prior)))
        .flat_map(|(planet, prior)| {
            [PublicStructure::SpaceDock, PublicStructure::OrbitalRailgun].into_iter().filter_map(
                move |structure| {
                    let unit = structure.unit();
                    let had_structure = prior.army.amount(&unit) > 0;
                    let has_structure = planet.army.amount(&unit) > 0;
                    let (change, owner) = if !had_structure && has_structure {
                        let owner = planet.owned?;
                        if owner == local_player_id {
                            return None;
                        }
                        (PublicStructureChange::Built, owner)
                    } else if had_structure && !has_structure {
                        let report = battle_that_destroyed(current, planet.id, unit)?;
                        if report.mission.owner == local_player_id
                            || report.planet.controlled == Some(local_player_id)
                        {
                            return None;
                        }
                        (PublicStructureChange::Destroyed, report.planet.owned.or(prior.owned)?)
                    } else {
                        return None;
                    };
                    let verb = match change {
                        PublicStructureChange::Built => "built",
                        PublicStructureChange::Destroyed => "destroyed",
                    };
                    let mut notification = MessageMsg::info(format!(
                        "{} {} has been {verb} on planet {}.",
                        structure.article(),
                        structure.label(),
                        planet.name
                    ));
                    if !planet.is_destroyed {
                        let action = match change {
                            PublicStructureChange::Built => {
                                MessageAction::FocusStructure(planet.id, structure)
                            },
                            PublicStructureChange::Destroyed => {
                                MessageAction::FocusPlanet(planet.id)
                            },
                        };
                        notification = notification.with_action(action);
                    }
                    Some((
                        PublicStructureChangeMsg {
                            planet: planet.id,
                            structure,
                            change,
                            owner,
                        },
                        notification,
                    ))
                },
            )
        })
        .collect()
}

/// Builds a local draft only when it belongs to the canonical turn being displayed.
fn gameplay_draft_projection(
    state: &GameModel,
    player_id: PlayerId,
    pending: &PendingTurnCommands,
    session: &MultiplayerSession,
) -> Option<GameModel> {
    let patrol_upkeep =
        state.missions.iter().any(|mission| mission.owner == player_id && mission.is_patrolling());
    let current_turn = pending.turn == state.turn;
    (patrol_upkeep
        || (current_turn
            && (!pending.commands.is_empty()
                || state.trade_outgoing(player_id).total() > 0
                || session
                    .joint_attacks
                    .iter()
                    .any(|invitation| invitation.launched && invitation.turn == state.turn))))
    .then(|| {
        session.preview_commands(
            state,
            player_id,
            if current_turn {
                &pending.commands
            } else {
                &[]
            },
        )
    })
    .and_then(Result::ok)
    .map(|mut preview| {
        if !current_turn || pending.commands.is_empty() {
            preview.orbital_strikes.clone_from(&state.orbital_strikes);
        }
        preview
    })
}

/// Rebuilds recovered orders while preserving the planet/mission the player just opened.
pub(crate) fn refresh_turn_draft(
    mut refresh: MessageReader<RefreshTurnDraft>,
    mut commands: Commands,
    session: Res<MultiplayerSession>,
    pending: Res<PendingTurnCommands>,
    mut messages: MessageWriter<MessageMsg>,
) {
    if refresh.read().count() == 0 {
        return;
    }
    let (Some(record), Some(member)) = (&session.active_game, &session.membership) else {
        return;
    };
    if pending.turn != record.persisted.state.turn {
        return;
    }
    let draft =
        pending.commands.iter().chain(&pending.queued_commands).cloned().collect::<Vec<_>>();
    match session.preview_commands(&record.persisted.state, member.player_id, &draft) {
        Ok(model) => {
            if let Ok(player) = model.player(member.player_id) {
                commands.insert_resource(model.map.clone());
                commands.insert_resource(player.clone());
                commands.insert_resource(Missions(filter_missions(
                    &model.missions,
                    &model.map,
                    player,
                )));
                commands.insert_resource(OrbitalStrikes(model.orbital_strikes.clone()));
            }
        },
        Err(error) => {
            let error = session.error_with_player_names(&error.to_string());
            messages.write(MessageMsg::error(format!("Could not restore turn orders: {error}")));
        },
    }
}

/// Copies the canonical multiplayer snapshot into the live gameplay resources.
fn install_gameplay_projection(
    commands: &mut Commands,
    session: &MultiplayerSession,
    pending: &mut PendingTurnCommands,
    settings: &mut Settings,
    next_game_state: &mut NextState<GameState>,
    start_turn: &mut MessageWriter<StartTurnMsg>,
    skip_battle: bool,
    skip_end_game: bool,
    present_turn: bool,
    public_planet_destructions: Vec<PlanetId>,
) -> bool {
    let (Some(record), Some(membership)) = (&session.active_game, &session.membership) else {
        return false;
    };
    // A newly advanced canonical turn carries the public Railgun outcome that must be animated.
    // Previewing an empty draft clears that history, so only build a draft projection when the
    // local commands actually belong to the canonical turn being installed.
    let preview =
        gameplay_draft_projection(&record.persisted.state, membership.player_id, pending, session);
    let model = preview.as_ref().unwrap_or(&record.persisted.state);
    let Ok(player) = model.player(membership.player_id) else {
        return false;
    };
    let Ok(turn) = usize::try_from(model.turn) else {
        return false;
    };

    settings.turn = turn;
    settings.n_planets = model.rules.planets_per_player;
    settings.p_colonizable = model.rules.colonizable_percent;
    settings.p_moons = model.rules.moons_percent;
    if pending.turn != model.turn {
        pending.reset(model.turn);
    }
    commands.insert_resource(model.map.clone());
    commands.insert_resource(player.clone());
    commands.insert_resource(Missions(filter_missions(&model.missions, &model.map, player)));
    commands.insert_resource(OrbitalStrikes(model.orbital_strikes.clone()));
    commands.insert_resource(PublicPlanetDestructions(public_planet_destructions));
    commands.insert_resource(if present_turn {
        UiState::default()
    } else {
        UiState {
            focus_planet: Some(player.home_planet),
            to_selected: true,
            ..default()
        }
    });
    if present_turn {
        start_turn.write(StartTurnMsg::new(skip_battle, skip_end_game));
    }
    next_game_state.set(GameState::Playing);
    true
}

#[cfg(test)]
#[path = "../../tests/core/loading.rs"]
mod tests;
