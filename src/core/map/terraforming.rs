//! Public, camera-local playback for active and completed terraforming projects.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::sprite::Anchor;
use bevy::text::TextLayoutInfo;

use super::ambience::{noise, smooth};
use super::model::{Map, MapCmp};
use super::planet::{Planet, PlanetId, PlanetKind};
use super::systems::{update_planet_info, PlanetCmp, PlanetNameCmp};
use crate::core::assets::WorldAssets;
use crate::core::constants::PLANET_Z;
use crate::core::identity::PlayerId;
use crate::core::loading::{
    announce_initial_terraforming, refresh_gameplay_projection, refresh_turn_draft,
};
use crate::core::player::Player;
use crate::core::settings::Settings;
use crate::core::states::{AppState, GameState};
use crate::core::terraforming::TerraformingProject;
use crate::core::ui::systems::UiState;
use crate::core::utils::despawn;
use crate::multiplayer::client::MultiplayerSession;

pub(crate) const REVEAL_TOAST_SECONDS: u64 = 20;
const REVEAL_SECONDS: f32 = 3.2;
const SWAP_SECONDS: f32 = 1.25;
const CLOUD_CELL: u32 = 192;
const CLOUD_COLUMNS: u32 = 4;
const CLOUD_FRAMES: usize = 16;

/// Keeps atmosphere and surface infrastructure in sync with the art being revealed.
#[derive(Resource, Default)]
pub(crate) struct TerraformingAppearance(BTreeSet<PlanetId>);

impl TerraformingAppearance {
    pub(crate) fn kind(&self, planet: &Planet) -> PlanetKind {
        planet
            .terraforming_completion
            .filter(|_| self.0.contains(&planet.id))
            .map_or(planet.kind, |completion| completion.previous_kind)
    }
}

#[derive(Resource, Default)]
struct Playback {
    reveals: BTreeMap<PlanetId, Reveal>,
}

struct Reveal {
    turn: u64,
    elapsed: f32,
}

#[derive(Component, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    SurfaceReveal,
    Atmosphere,
    Reaction,
    Clouds(usize),
    Flash,
}

impl Layer {
    const ALL: [Self; 6] = [
        Self::SurfaceReveal,
        Self::Atmosphere,
        Self::Reaction,
        Self::Clouds(0),
        Self::Clouds(1),
        Self::Flash,
    ];
}

#[derive(Component)]
struct TerraformingEffect {
    planet: PlanetId,
    layer: Layer,
}

/// One local audio emitter per visible terraforming animation, including the final reveal.
#[derive(Component)]
pub(crate) struct TerraformingSoundSource {
    /// Full strength during conversion, falling to silence during completion playback.
    pub(crate) strength: f32,
}

#[derive(Resource)]
struct Textures {
    atmosphere: Handle<Image>,
    reaction: Handle<Image>,
    clouds: Handle<Image>,
    flash: Handle<Image>,
}

impl FromWorld for Textures {
    fn from_world(world: &mut World) -> Self {
        let mut images = world.resource_mut::<Assets<Image>>();
        Self {
            atmosphere: images.add(effect_texture(Layer::Atmosphere)),
            reaction: images.add(effect_texture(Layer::Reaction)),
            clouds: images.add(effect_texture(Layer::Clouds(0))),
            flash: images.add(effect_texture(Layer::Flash)),
        }
    }
}

fn fractured_field(point: Vec3) -> f32 {
    noise(point) * 0.57 + noise(point * 2.13) * 0.29 + noise(point * 4.31) * 0.14
}

fn atmospheric_pixel(layer: Layer, point: Vec2, phase: f32) -> [u8; 4] {
    let radius = point.length();
    let (brightness, opacity) = match layer {
        Layer::Atmosphere => {
            // Uneven masses of ionized dust rise beyond the limb and dissipate into space.
            let direction = point.normalize_or_zero();
            let turbulent = fractured_field(direction.extend(radius * 1.8) * 5.0);
            let distance = radius - 0.69;
            let corona = (-(distance / 0.045).powi(2)).exp() * (0.25 + turbulent * 0.50);
            let haze = (-(distance / 0.13).powi(2)).exp() * (0.17 + turbulent * 0.22);
            let plume = smooth((turbulent - 0.42) * 4.0)
                * smooth(distance / 0.035)
                * smooth((0.23 - distance) / 0.23)
                * 0.67;
            (0.75 + turbulent * 0.25, (corona + haze + plume).min(1.0))
        },
        Layer::Reaction | Layer::Clouds(_) => {
            if radius >= 0.995 {
                return [0; 4];
            }
            // Sample a globe rather than a flat spiral; clouds compress naturally at its limb.
            let depth = (1.0 - radius * radius).sqrt();
            let sphere = Vec3::new(
                point.x * phase.cos() + depth * phase.sin(),
                point.y,
                depth * phase.cos() - point.x * phase.sin(),
            );
            let warp = Vec3::new(
                noise(sphere * 3.2 + Vec3::splat(18.0)),
                noise(sphere * 3.7 + Vec3::splat(53.0)),
                noise(sphere * 2.9 + Vec3::splat(91.0)),
            );
            let limb = smooth((0.995 - radius) / 0.065);
            if layer == Layer::Reaction {
                let terrain = fractured_field(sphere * 4.0 + warp * 1.4 + Vec3::splat(12.0));
                let fissure = (-((terrain - 0.53) / 0.028).powi(2)).exp();
                let hot_ground = smooth((terrain - 0.46) * 4.0);
                let strength = fissure * 0.68 + hot_ground * 0.36;
                (0.63 + fissure * 0.34, strength * limb * (0.45 + depth * 0.55))
            } else {
                let clouds = fractured_field(sphere * 4.8 + warp * 2.8 + Vec3::splat(73.0));
                let shear = (sphere.y * 11.0 + warp.x * 6.0).sin() * 0.5 + 0.5;
                let density = smooth((clouds * 0.88 + shear * 0.12 - 0.35) * 3.6);
                let light = smooth((clouds - 0.36) * 3.0);
                (0.24 + light * 0.76, density * limb * (0.52 + depth * 0.48))
            }
        },
        Layer::Flash => (1.0, smooth((1.0 - radius) / 0.45).powi(2)),
        Layer::SurfaceReveal => unreachable!("reveal uses the planet artwork"),
    };
    let light = (brightness.clamp(0.0, 1.0) * 255.0) as u8;
    [light, light, light, (opacity.clamp(0.0, 1.0) * 255.0) as u8]
}

fn effect_texture(layer: Layer) -> Image {
    let animated = matches!(layer, Layer::Clouds(_));
    let (size, columns, rows) = if animated {
        (CLOUD_CELL, CLOUD_COLUMNS, CLOUD_FRAMES as u32 / CLOUD_COLUMNS)
    } else {
        (256, 1, 1)
    };
    let width = size * columns;
    let height = size * rows;
    let mut pixels = vec![0; (width * height * 4) as usize];
    for frame in 0..columns * rows {
        let phase = frame as f32 / CLOUD_FRAMES as f32 * TAU;
        for y in 0..size {
            for x in 0..size {
                let point =
                    Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / size as f32 * 2.0 - Vec2::ONE;
                let index = (((frame / columns * size + y) * width + frame % columns * size + x)
                    * 4) as usize;
                pixels[index..index + 4].copy_from_slice(&atmospheric_pixel(layer, point, phase));
            }
        }
    }
    let mut image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = bevy::image::ImageSampler::linear();
    image
}

fn cloud_frame(frame: usize) -> Rect {
    let frame = (frame % CLOUD_FRAMES) as u32;
    let x = (frame % CLOUD_COLUMNS * CLOUD_CELL) as f32;
    let y = (frame / CLOUD_COLUMNS * CLOUD_CELL) as f32;
    Rect::new(x, y, x + CLOUD_CELL as f32, y + CLOUD_CELL as f32)
}

struct Visual {
    phase: f32,
    reveal: Option<f32>,
    new_art: Option<Handle<Image>>,
}

impl Visual {
    fn fade(&self) -> f32 {
        self.reveal.map_or(1.0, |age| 1.0 - smooth(age / REVEAL_SECONDS))
    }
}

fn pose(layer: Layer, visual: &Visual, size: f32) -> (Vec2, f32, Color, Option<Rect>) {
    let phase = visual.phase;
    let reveal_age = visual.reveal.unwrap_or_default();
    let fade = visual.fade();
    let pulse = 0.8 + 0.2 * (phase * 1.2).sin().powi(2);
    let mut rect = None;
    // Keep the active palette and motion independent of the destination and project duration.
    let (diameter, rotation, color) = match layer {
        Layer::SurfaceReveal => {
            let alpha = visual
                .reveal
                .filter(|age| *age < SWAP_SECONDS)
                .map_or(0.0, |age| smooth((age - 0.20) / (SWAP_SECONDS - 0.20)));
            (1.0, 0.0, Color::WHITE.with_alpha(alpha))
        },
        Layer::Atmosphere => (
            1.45 + reveal_age * 0.055,
            phase * 0.14,
            Color::srgb(0.38, 0.80, 1.0).with_alpha(pulse * fade),
        ),
        Layer::Reaction => {
            (1.0, phase * 0.045, Color::srgb(1.0, 0.65, 0.30).with_alpha(pulse * fade))
        },
        Layer::Clouds(index) => {
            let cycle = (phase / 19.0).fract() * CLOUD_FRAMES as f32;
            rect = Some(cloud_frame(cycle.floor() as usize + index));
            let blend = smooth(cycle.fract());
            let weight = if index == 0 {
                1.0 - blend
            } else {
                blend
            };
            (1.0, -0.32, Color::srgb(0.80, 0.93, 1.0).with_alpha(weight * 0.88 * fade))
        },
        Layer::Flash => {
            let alpha = visual
                .reveal
                .map_or(0.0, |age| (-((age - SWAP_SECONDS) / 0.45).powi(2)).exp() * 0.75);
            (1.15 + reveal_age * 0.12, 0.0, Color::srgb(0.77, 0.95, 1.0).with_alpha(alpha))
        },
    };
    (Vec2::splat(diameter * size), rotation, color, rect)
}

fn animate_terraforming(
    mut commands: Commands,
    time: Res<Time>,
    map: Res<Map>,
    session: Res<MultiplayerSession>,
    player: Res<Player>,
    assets: Res<WorldAssets>,
    textures: Res<Textures>,
    mut playback: ResMut<Playback>,
    mut appearance: ResMut<TerraformingAppearance>,
    mut planets: Query<(&PlanetCmp, &mut Sprite), Without<TerraformingEffect>>,
    mut effects: Query<
        (
            Entity,
            &TerraformingEffect,
            &mut Sprite,
            &mut Transform,
            Option<&mut TerraformingSoundSource>,
        ),
        Without<PlanetCmp>,
    >,
) {
    let canonical = session.active_game.as_ref().map(|record| &record.persisted.state);
    let dt = time.delta_secs();
    let mut visuals = BTreeMap::new();
    let mut old_art = BTreeSet::new();
    let public_map = canonical.map_or(&*map, |model| &model.map);
    playback.reveals.retain(|id, reveal| {
        public_map
            .try_get(*id)
            .and_then(|planet| planet.terraforming_completion)
            .is_some_and(|completion| completion.turn == reveal.turn)
    });
    for (marker, mut sprite) in &mut planets {
        let planet = map.get(marker.id);
        if planet.is_destroyed {
            continue;
        }
        let elapsed = time.elapsed_secs() + marker.id as f32 * 0.7;
        // The ordering player sees their committed draft immediately. Other clients only see the
        // canonical project once the turn resolves.
        let public_planet = public_map.try_get(planet.id).unwrap_or(planet);
        let draft_started = planet.terraforming.is_some_and(|project| {
            project.owner == player.id
                && canonical.is_some_and(|model| project.ordered_turn == model.turn)
        });
        if let Some(completion) = public_planet.terraforming_completion.filter(|_| !draft_started) {
            let reveal = playback.reveals.entry(planet.id).or_insert(Reveal {
                turn: completion.turn,
                elapsed: 0.0,
            });
            // Start the reveal once when this completed turn first appears on the map.
            // Keep its finished playback entry until the canonical completion record expires.
            reveal.elapsed = (reveal.elapsed + dt).min(REVEAL_SECONDS);
            // A canonical completion can arrive before the local map projection is refreshed.
            // Read the replacement art from that completion's authoritative planet every frame.
            let new_image = assets.image(public_planet.image());
            if reveal.elapsed < SWAP_SECONDS {
                sprite.image = assets.image(format!("planet{}", completion.previous_image));
                old_art.insert(planet.id);
            } else {
                sprite.image = new_image.clone();
            }
            if reveal.elapsed < REVEAL_SECONDS {
                visuals.insert(
                    planet.id,
                    Visual {
                        phase: elapsed,
                        reveal: Some(reveal.elapsed),
                        new_art: Some(new_image),
                    },
                );
            }
            // Even if the local map still shows the old project, the completed snapshot wins.
            continue;
        }
        if appearance.0.contains(&planet.id) {
            // If another turn supersedes the completion mid-reveal, restore the current art.
            sprite.image = assets.image(public_planet.image());
        }
        if planet
            .terraforming
            .zip(canonical.map(|model| model.turn))
            .is_some_and(|(project, turn)| project.ordered_turn < turn || draft_started)
        {
            visuals.insert(
                planet.id,
                Visual {
                    phase: elapsed,
                    reveal: None,
                    new_art: None,
                },
            );
        }
    }
    if appearance.0 != old_art {
        appearance.0 = old_art;
    }
    let mut existing = BTreeSet::new();
    for (entity, effect, mut sprite, mut transform, sound) in &mut effects {
        let Some(visual) = visuals.get(&effect.planet) else {
            commands.entity(entity).despawn();
            continue;
        };
        existing.insert((effect.planet, effect.layer));
        let (size, rotation, color, rect) =
            pose(effect.layer, visual, map.get(effect.planet).size());
        sprite.custom_size = Some(size);
        sprite.color = color;
        sprite.rect = rect;
        if effect.layer == Layer::SurfaceReveal {
            sprite.image = visual.new_art.clone().unwrap_or_else(|| textures.flash.clone());
        }
        transform.rotation = Quat::from_rotation_z(rotation);
        if let Some(mut sound) = sound {
            sound.strength = visual.fade();
        }
    }
    for (id, visual) in visuals {
        let planet = map.get(id);
        for (index, layer) in Layer::ALL.into_iter().enumerate() {
            if existing.contains(&(id, layer)) {
                continue;
            }
            let (size, rotation, color, rect) = pose(layer, &visual, planet.size());
            let image = match layer {
                Layer::SurfaceReveal => {
                    visual.new_art.clone().unwrap_or_else(|| textures.flash.clone())
                },
                Layer::Atmosphere => textures.atmosphere.clone(),
                Layer::Reaction => textures.reaction.clone(),
                Layer::Clouds(_) => textures.clouds.clone(),
                Layer::Flash => textures.flash.clone(),
            };
            let depth = if layer == Layer::SurfaceReveal {
                0.008
            } else {
                0.28 + index as f32 * 0.01
            };
            let mut effect = commands.spawn((
                Sprite {
                    image,
                    custom_size: Some(size),
                    color,
                    rect,
                    ..default()
                },
                Transform::from_translation(planet.position.extend(PLANET_Z + depth))
                    .with_rotation(Quat::from_rotation_z(rotation)),
                Pickable::IGNORE,
                TerraformingEffect {
                    planet: id,
                    layer,
                },
                MapCmp,
            ));
            if layer == Layer::Atmosphere {
                effect.insert(TerraformingSoundSource {
                    strength: visual.fade(),
                });
            }
        }
    }
}

fn terraforming_hover_counter(
    project: TerraformingProject,
    viewer: PlayerId,
    turn: u64,
) -> Option<String> {
    (project.owner == viewer).then(|| {
        let total = TerraformingProject::duration(project.level);
        let current = turn.saturating_sub(project.ordered_turn).saturating_add(1).min(total);
        format!("{current}/{total}")
    })
}

#[derive(Component)]
struct TerraformingCounter;

fn sync_terraforming_counter(
    mut commands: Commands,
    map: Res<Map>,
    state: Res<UiState>,
    player: Res<Player>,
    settings: Res<Settings>,
    names: Query<(Entity, &ChildOf, &TextLayoutInfo, &TextFont, &TextColor), With<PlanetNameCmp>>,
    planets: Query<&PlanetCmp>,
    mut counters: Query<(Entity, &ChildOf, &mut Text2d, &mut Transform), With<TerraformingCounter>>,
) {
    let target = state.hovered_planet().and_then(|id| {
        let project = map.try_get(id)?.terraforming?;
        let counter = terraforming_hover_counter(project, player.id, settings.turn as u64)?;
        let (name, _, layout, font, color) = names.iter().find(|(_, parent, layout, _, _)| {
            layout.size.x > 0.0 && planets.get(parent.parent()).is_ok_and(|planet| planet.id == id)
        })?;
        // The name is centered on its planet; the counter inherits its raster and zoom scale.
        let x = layout.size.x * 0.5 + layout.size.y * 0.3;
        Some((name, counter, x, font, color))
    });
    let mut existing = false;
    for (entity, parent, mut text, mut transform) in &mut counters {
        match &target {
            Some((name, counter, x, _, _)) if parent.parent() == *name && !existing => {
                if text.0 != *counter {
                    text.0.clone_from(counter);
                }
                transform.translation.x = *x;
                existing = true;
            },
            _ => commands.entity(entity).try_despawn(),
        }
    }
    if let Some((name, counter, x, font, color)) = target.filter(|_| !existing) {
        commands.spawn((
            Text2d::new(counter),
            font.clone(),
            *color,
            Anchor::CENTER_LEFT,
            Transform::from_xyz(x, 0.0, 0.01),
            Pickable::IGNORE,
            TerraformingCounter,
            ChildOf(name),
        ));
    }
}

pub(crate) struct TerraformingAnimationPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct TerraformingAnimationSet;

impl Plugin for TerraformingAnimationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Textures>()
            .init_resource::<Playback>()
            .init_resource::<TerraformingAppearance>()
            .add_systems(
                OnEnter(AppState::Game),
                (
                    announce_initial_terraforming,
                    |mut playback: ResMut<Playback>,
                     mut appearance: ResMut<TerraformingAppearance>| {
                        *playback = Playback::default();
                        appearance.0.clear();
                    },
                ),
            )
            .add_systems(
                Update,
                animate_terraforming
                    .after(refresh_gameplay_projection)
                    .after(refresh_turn_draft)
                    .after(update_planet_info)
                    .in_set(TerraformingAnimationSet)
                    .run_if(in_state(AppState::Game).and_then(in_state(GameState::Playing))),
            )
            .add_systems(
                PostUpdate,
                sync_terraforming_counter
                    .after(bevy::sprite::update_text2d_layout)
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(in_state(AppState::Game).and_then(in_state(GameState::Playing))),
            )
            .add_systems(OnExit(GameState::Playing), despawn::<TerraformingCounter>);
    }
}

#[cfg(test)]
#[path = "../../../tests/core/map_terraforming.rs"]
mod tests;
