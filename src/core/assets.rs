//! Deferred menu/gameplay asset registry backed by reproducibly generated KTX2 textures.

use std::collections::HashMap;

use bevy::asset::{
    AssetLoadError, AssetServer, DependencyLoadState, LoadState, RecursiveDependencyLoadState,
    UntypedHandle,
};
use bevy::prelude::*;
use bevy_kira_audio::AudioSource;
use strum::IntoEnumIterator;

use crate::core::basis_texture::BasisTextureSettings;
use crate::core::map::planet::PlanetKind;
use crate::core::map::scenery::CelestialKind;
use crate::utils::NameFromEnum;

/// NASA asteroid cutouts used by the decorative map belt.
pub(crate) const ASTEROID_IMAGE_NAMES: &[&str] = &[
    "ag5",
    "annefrank",
    "bennu",
    "braille",
    "dinkinesh",
    "donaldjohanson",
    "eros",
    "gaspra",
    "hq124",
    "ida",
    "mathilde",
    "vesta",
];

/// Fallback when Bevy reports a failed gameplay handle without a more specific cause.
pub(crate) const GAMEPLAY_ASSET_LOAD_FAILURE: &str =
    "A gameplay asset or one of its dependencies failed to load.";
pub(crate) const PLANET_TERRAFORMER_IMAGE: &str = "planet terraformer";
pub(crate) const GAS_PLANET_TERRAFORMER_IMAGE: &str = "gas planet terraformer";
pub(crate) const PLANET_ADMINISTRATION_IMAGE: &str = "planet colonial administration";
pub(crate) const GAS_PLANET_ADMINISTRATION_IMAGE: &str = "gas planet colonial administration";

/// Isometric cutouts derived from the shop roster for cinematic battle playback.
pub(crate) const CINEMATIC_IMAGE_NAMES: &[&str] = &[
    "cinematic probe",
    "cinematic colony ship",
    "cinematic light fighter",
    "cinematic heavy fighter",
    "cinematic destroyer",
    "cinematic cruiser",
    "cinematic bomber",
    "cinematic battleship",
    "cinematic dreadnought",
    "cinematic war sun",
    "cinematic crawler",
    "cinematic repair truck",
    "cinematic rocket launcher",
    "cinematic light laser",
    "cinematic heavy laser",
    "cinematic gauss cannon",
    "cinematic ion cannon",
    "cinematic plasma turret",
    "cinematic antiballistic missile",
    "cinematic interplanetary missile",
    "cinematic solar satellite",
    "cinematic recycler",
    "cinematic command relay",
    "cinematic trading post",
    "cinematic sensor phalanx",
    "cinematic jump gate",
    "cinematic orbital railgun",
    "cinematic space dock",
    "cinematic metal mine",
    "cinematic crystal mine",
    "cinematic deuterium synthesizer",
    "cinematic shipyard",
    "cinematic factory",
    "cinematic missile silo",
];

/// Eight-frame weapon cycles, with invariant foundations and registered muzzle points.
/// The War Sun uses its complete cinematic cutout with procedural charge and beam effects.
pub(crate) const CINEMATIC_FIRING_IMAGE_NAMES: &[&str] = &[
    "firing light fighter",
    "firing heavy fighter",
    "firing destroyer",
    "firing cruiser",
    "firing bomber",
    "firing battleship",
    "firing dreadnought",
    "firing rocket launcher",
    "firing light laser",
    "firing heavy laser",
    "firing gauss cannon",
    "firing ion cannon",
    "firing plasma turret",
    "firing space dock",
];

/// Two large globe cutouts per planet/moon kind, used only by the combat camera.
pub(crate) const CINEMATIC_PLANET_IMAGE_NAMES: &[&str] = &[
    "planet dry 1",
    "planet dry 2",
    "planet gas 1",
    "planet gas 2",
    "planet ice 1",
    "planet ice 2",
    "planet metallic 1",
    "planet metallic 2",
    "planet water 1",
    "planet water 2",
    "planet blue 1",
    "planet blue 2",
    "planet brown 1",
    "planet brown 2",
    "planet gray 1",
    "planet gray 2",
    "planet red 1",
    "planet red 2",
    "planet yellow 1",
    "planet yellow 2",
];

/// Gas-world settlements use floating platforms, matching their strategic-map buildings.
pub(crate) const CINEMATIC_GAS_BUILDING_IMAGE_NAMES: &[&str] = &[
    "cinematic gas metal mine",
    "cinematic gas crystal mine",
    "cinematic gas deuterium synthesizer",
    "cinematic gas shipyard",
    "cinematic gas factory",
    "cinematic gas missile silo",
];

/// Image handle plus atlas metadata used by animated sprite systems.
#[derive(Clone)]
pub struct TextureInfo {
    /// Optimized source image.
    pub image: Handle<Image>,
    /// Atlas layout and current frame.
    pub atlas: TextureAtlas,
    /// Highest valid zero-based frame index.
    pub last_index: usize,
}

/// Logical lifecycle of deferred gameplay assets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GameplayAssetState {
    /// Only menu assets have been requested.
    #[default]
    Deferred,
    /// World, unit, combat, effect, and audio assets are loading.
    Loading,
    /// Every gameplay handle and dependency is ready.
    Ready,
    /// At least one gameplay asset or dependency could not be loaded.
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HandleLoadStatus {
    Pending,
    Ready,
    Failed,
}

/// Deduplicated handles partitioned into a minimal menu group and a deferred gameplay group.
#[derive(Resource)]
pub struct WorldAssets {
    audio: HashMap<String, Handle<AudioSource>>,
    fonts: HashMap<String, Handle<Font>>,
    pub(crate) images: HashMap<String, Handle<Image>>,
    /// Premultiplied artwork overrides for images also used as straight-alpha map masks.
    pub(crate) ui_images: HashMap<String, Handle<Image>>,
    textures: HashMap<String, TextureInfo>,
    menu_handles: Vec<UntypedHandle>,
    gameplay_handles: Vec<UntypedHandle>,
    gameplay_state: GameplayAssetState,
    gameplay_error: Option<String>,
}

impl WorldAssets {
    /// Returns an audio handle or a harmless default while reporting a missing registry key.
    pub fn audio(&self, name: impl AsRef<str>) -> Handle<AudioSource> {
        self.audio.get(name.as_ref()).cloned().unwrap_or_else(|| {
            error!("missing audio asset key: {}", name.as_ref());
            Handle::default()
        })
    }

    /// Returns a font handle or a harmless default while reporting a missing registry key.
    pub fn font(&self, name: impl AsRef<str>) -> Handle<Font> {
        self.fonts.get(name.as_ref()).cloned().unwrap_or_else(|| {
            error!("missing font asset key: {}", name.as_ref());
            Handle::default()
        })
    }

    /// Returns an image handle or a harmless default while reporting a missing registry key.
    pub fn image(&self, name: impl AsRef<str>) -> Handle<Image> {
        self.images.get(name.as_ref()).cloned().unwrap_or_else(|| {
            error!("missing image asset key: {}", name.as_ref());
            Handle::default()
        })
    }

    /// Returns texture-atlas metadata or an empty fallback for a missing key.
    pub fn texture(&self, name: impl AsRef<str>) -> TextureInfo {
        self.textures.get(name.as_ref()).cloned().unwrap_or_else(|| {
            error!("missing texture asset key: {}", name.as_ref());
            TextureInfo {
                image: Handle::default(),
                atlas: TextureAtlas::default(),
                last_index: 0,
            }
        })
    }

    /// Returns whether every boot/menu asset and recursive dependency is loaded.
    pub fn menu_ready(&self, server: &AssetServer) -> bool {
        handles_ready(server, &self.menu_handles)
    }

    /// Counts completed asset groups, including recursive dependencies, for the loading UI.
    pub(crate) fn loading_progress(&self, server: &AssetServer, gameplay: bool) -> f32 {
        let handles = if gameplay {
            &self.gameplay_handles
        } else {
            &self.menu_handles
        };
        if handles.is_empty() {
            return 0.0;
        }
        let loaded =
            handles.iter().filter(|handle| server.is_loaded_with_dependencies(handle.id())).count();
        loaded as f32 / handles.len() as f32
    }

    /// Reports a broken startup asset instead of leaving boot waiting indefinitely.
    pub(crate) fn menu_error(&self, server: &AssetServer) -> Option<String> {
        first_handle_failure(server, &self.menu_handles)
    }

    /// Names actual pending work rather than cycling through fictional loading messages.
    pub(crate) fn gameplay_loading_activity(&self, server: &AssetServer) -> &'static str {
        let pending = self
            .gameplay_handles
            .iter()
            .find(|handle| !server.is_loaded_with_dependencies(handle.id()));
        let Some(path) = pending.and_then(|handle| server.get_path(handle.id())) else {
            return "Preparing your galaxy and turn…";
        };
        let path = path.path();
        if path.starts_with("audio") {
            "Loading music and sound effects…"
        } else if path.starts_with("images/planets") {
            "Loading planets and moons…"
        } else if path.starts_with("images/ships") {
            "Loading fleets and shipyards…"
        } else if path.starts_with("images/animations") || path.starts_with("images/cinematic") {
            "Loading combat artwork and effects…"
        } else if path.starts_with("images/bg") {
            "Loading space backgrounds…"
        } else {
            "Loading the galaxy and command interface…"
        }
    }

    /// Starts loading gameplay groups once, preserving shared menu handles.
    pub fn begin_gameplay_loading(
        &mut self,
        server: &AssetServer,
        layouts: &mut Assets<TextureAtlasLayout>,
    ) {
        if self.gameplay_state != GameplayAssetState::Deferred {
            return;
        }
        self.gameplay_state = GameplayAssetState::Loading;
        self.gameplay_error = None;

        for name in [
            "warning",
            "victory",
            "draw",
            "defeat",
            "music",
            "horn",
            "drums",
            "repair",
            "explosion",
            "short explosion",
            "large explosion",
            "death ray",
            "construction",
            "booster",
            "launch",
            "star ambience",
            "terraforming",
            "shield impact",
            "laser fire",
            "missile fire",
            "fauna electric",
            "fauna pulse",
            "fauna acid",
            "fauna roar",
            "fauna dragon",
        ] {
            load_audio(server, &mut self.audio, &mut self.gameplay_handles, name);
        }
        // Aliases keep their cooldowns and simultaneous-instance limits independent.
        for (name, source) in [
            ("beam fire", "death ray"),
            ("bomb release", "launch"),
            ("probe retreat", "booster"),
            ("raid loot", "message"),
            // A short, pitched-up booster pass reads as a missile crossing the target and
            // continuing into the distance without adding another sourced audio asset.
            ("missile miss", "booster"),
        ] {
            load_audio_alias(server, &mut self.audio, &mut self.gameplay_handles, name, source);
        }

        self.load_gameplay_images(
            server,
            "icons",
            &[
                "won",
                "lost",
                "eye",
                "missile",
                "logs",
                "convert",
                "convert hover",
                "recall",
                "recall hover",
            ],
        );
        // Faction-colored map artwork removes baked hue before the sprite tint so highlights and
        // shadows cannot skew one player's color toward a different tone. This also preserves the
        // Phalanx's metal panels and highlights instead of flattening each drone to its silhouette.
        // UI variants keep the detailed source artwork and premultiply it for egui.
        for name in [
            "dock",
            "orbital railgun marker",
            "jump gate marker",
            "recycler marker",
            "solar satellite marker",
            "command relay marker",
            "trading post marker",
            "sensor phalanx marker",
            "planetary shield marker",
            "mission",
            "mission colonize",
            "mission destroy",
            "mission missile",
            "mission spy",
        ] {
            let path = format!("images/icons/{name}.basisu.ktx2");
            let handle: Handle<Image> = server
                .load_builder()
                .with_settings(|settings: &mut BasisTextureSettings| {
                    settings.neutral_luminance = true;
                    settings.ui_variant = true;
                    settings.linear_filtering = true;
                })
                .load(path.clone());
            let ui_handle: Handle<Image> = server
                .load_builder()
                .with_settings(|settings: &mut BasisTextureSettings| {
                    settings.ui_variant = true;
                    settings.linear_filtering = true;
                })
                .load(format!("{path}#ui"));
            self.gameplay_handles.push(ui_handle.clone().untyped());
            self.ui_images.insert(name.to_string(), ui_handle);
            self.gameplay_handles.push(handle.clone().untyped());
            self.images.insert(name.to_string(), handle);
        }
        self.load_gameplay_images(
            server,
            "bg",
            &["bg", "combat", "fauna combat blue", "fauna combat violet", "fauna combat amber"],
        );
        self.load_combat_result_images(server);
        self.load_gameplay_images(server, "ui", &["panel"]);
        self.load_gameplay_images(server, "ambient", &["wreckage"]);
        for name in ["development", "facilities", "gas-development"] {
            self.load_gameplay_linear_image(
                server,
                name,
                &format!("images/buildings/{name}.basisu.ktx2"),
            );
        }
        // Dedicated lunar silhouettes mirror their shop art instead of borrowing generic atlas
        // tiles. Unique registry keys avoid colliding with the shop-card image handles.
        for name in ["shipyard", "tidal generator", "orbital radar"] {
            self.load_gameplay_linear_image(
                server,
                &format!("moon {name}"),
                &format!("images/buildings/moon {name}.basisu.ktx2"),
            );
        }
        self.load_gameplay_linear_image(
            server,
            PLANET_TERRAFORMER_IMAGE,
            "images/buildings/planet terraformer.basisu.ktx2",
        );
        self.load_gameplay_linear_image(
            server,
            GAS_PLANET_TERRAFORMER_IMAGE,
            "images/buildings/gas planet terraformer.basisu.ktx2",
        );
        self.load_gameplay_linear_image(
            server,
            "colonial administration",
            "images/buildings/colonial administration.basisu.ktx2",
        );
        for (name, path) in [
            (
                PLANET_ADMINISTRATION_IMAGE,
                "images/buildings/planet colonial administration.basisu.ktx2",
            ),
            (
                GAS_PLANET_ADMINISTRATION_IMAGE,
                "images/buildings/gas planet colonial administration.basisu.ktx2",
            ),
        ] {
            self.load_gameplay_linear_image(server, name, path);
        }
        for name in ASTEROID_IMAGE_NAMES {
            load_linear_category_image(
                server,
                &mut self.images,
                &mut self.gameplay_handles,
                "ambient",
                name,
            );
        }
        self.load_gameplay_images(
            server,
            "resources",
            &[
                "turn",
                "no focus",
                "metal",
                "crystal",
                "deuterium",
                "energy",
                "withdrawal 75",
                "withdrawal 50",
                "withdrawal 25",
                "withdrawal immediate",
                "mine normal",
                "mine intensive",
                "mine suspended",
                "loan short",
                "loan medium",
                "loan long",
                "dock industrial",
                "dock bastion",
                "combat schematic",
                "combat cinematic",
                "senate expansion",
                "senate consolidation",
            ],
        );
        self.load_gameplay_images(
            server,
            "buildings",
            &[
                "lunar base",
                "tidal generator",
                "metal mine",
                "crystal mine",
                "deuterium synthesizer",
                "shipyard",
                "factory",
                "missile silo",
                "planetary shield",
                "reactor",
                "terraformer",
                "laboratory",
                "orbital radar",
                "senate",
            ],
        );
        self.load_gameplay_images(
            server,
            "orbitals",
            &[
                "solar satellite",
                "recycler",
                "command relay",
                "trading post",
                "sensor phalanx",
                "jump gate",
                "space dock",
                "orbital railgun",
            ],
        );
        self.load_gameplay_images(
            server,
            "defense",
            &[
                "crawler",
                "repair truck",
                "rocket launcher",
                "light laser",
                "heavy laser",
                "gauss cannon",
                "ion cannon",
                "plasma turret",
                "antiballistic missile",
                "interplanetary missile",
            ],
        );
        self.load_gameplay_images(
            server,
            "ships",
            &[
                "probe",
                "colony ship",
                "light fighter",
                "heavy fighter",
                "destroyer",
                "cruiser",
                "bomber",
                "battleship",
                "dreadnought",
                "war sun",
            ],
        );
        // These images are drawn through egui's rotated meshes. Preserve detailed edge alpha
        // with premultiplied blending and smooth sampling throughout banking and zooming.
        for name in CINEMATIC_IMAGE_NAMES
            .iter()
            .chain(CINEMATIC_FIRING_IMAGE_NAMES)
            .chain(CINEMATIC_PLANET_IMAGE_NAMES)
            .chain(CINEMATIC_GAS_BUILDING_IMAGE_NAMES)
        {
            let handle: Handle<Image> = server
                .load_builder()
                .with_settings(|settings: &mut BasisTextureSettings| {
                    settings.premultiply_alpha = true;
                    settings.linear_filtering = true;
                })
                .load(category_image_path("cinematic", name));
            self.gameplay_handles.push(handle.clone().untyped());
            self.images.insert((*name).to_string(), handle);
        }
        self.load_gameplay_images(
            server,
            "fauna",
            &[
                "aether ray",
                "ion wisp",
                "void manta",
                "void manta calf",
                "crystal leviathan",
                "crystal shardling",
                "gravemaw",
                "star kraken",
                "star kraken spawn",
                "nebula grazer",
                "nebula grazer calf",
                "rift serpent",
                "solar roc",
                "elder star dragon",
                "star dragon wyrmling",
                "nullstar behemoth",
            ],
        );
        self.load_gameplay_images(
            server,
            "fauna-map",
            &[
                "map aether ray",
                "map ion wisp",
                "map void manta",
                "map void manta calf",
                "map crystal leviathan",
                "map crystal shardling",
                "map gravemaw",
                "map star kraken",
                "map star kraken spawn",
                "map nebula grazer",
                "map nebula grazer calf",
                "map rift serpent",
                "map solar roc",
                "map elder star dragon",
                "map star dragon wyrmling",
                "map nullstar behemoth",
            ],
        );
        self.load_gameplay_images(
            server,
            "mission",
            &[
                "abandon",
                "allied attack",
                "battle plan",
                "tactic swarm",
                "tactic skirmish",
                "tactic breakthrough",
                "tactic siege",
                "tactic interception",
                "tactic bastion",
                "target standard",
                "target small ships",
                "target medium ships",
                "target capital ships",
                "protection standard",
                "protection screen capitals",
                "protection heavy cover",
                "protection protect bombers",
                "enemy fleet",
                "buildings",
                "orbitals",
                "fleet",
                "defenses",
                "deploy",
                "deploy cover",
                "protect",
                "protect cover",
                "colonize",
                "colonize cover",
                "attack",
                "attack cover",
                "raid",
                "raid cover",
                "patrol",
                "patrol cover",
                "expedition",
                "expedition cover",
                "intercept",
                "intercept cover",
                "deep space",
                "spy",
                "spy cover",
                "sabotage",
                "sabotage cover",
                "missile strike",
                "missile strike cover",
                "destroy",
                "destroy cover",
                "railgun strike",
            ],
        );
        self.load_gameplay_images(
            server,
            "combat",
            &[
                "hull",
                "shield",
                "damage",
                "production",
                "intelligence",
                "range",
                "speed",
                "fuel consumption",
                "rapid fire",
                "tactic affinity",
            ],
        );
        self.load_gameplay_images(server, "planets", &["unknown", "destroyed bg"]);
        self.load_gameplay_images(server, "animations", &["flame"]);
        self.load_combat_shared_images(server);
        for index in 1..=4 {
            let name = format!("solar star {index}");
            load_linear_category_image(
                server,
                &mut self.images,
                &mut self.gameplay_handles,
                "ambient",
                &name,
            );
        }
        self.load_gameplay_linear_image(server, "nebula", "images/ambient/nebula.basisu.ktx2");
        for kind in CelestialKind::ALL {
            for index in 1..=kind.frame_count() {
                let name = format!("{} {index}", kind.name());
                load_linear_category_image(
                    server,
                    &mut self.images,
                    &mut self.gameplay_handles,
                    "ambient",
                    &name,
                );
            }
        }

        for kind in PlanetKind::iter() {
            // Match map generation's available artwork; index zero is loaded above for wrecks.
            let prefix = if PlanetKind::moons().contains(&kind) {
                "moon"
            } else {
                "planet"
            };
            for index in kind.indices() {
                load_category_image(
                    server,
                    &mut self.images,
                    &mut self.gameplay_handles,
                    "planets",
                    &format!("{prefix}{index}"),
                );
            }
            let name = kind.to_lowername();
            load_category_image(
                server,
                &mut self.images,
                &mut self.gameplay_handles,
                "planets",
                &name,
            );
            let large = format!("{name} large");
            load_category_image(
                server,
                &mut self.images,
                &mut self.gameplay_handles,
                "planets",
                &large,
            );
        }

        self.add_texture(
            "explosion",
            TextureAtlasLayout::from_grid(UVec2::new(256, 256), 8, 6, None, None),
            47,
            layouts,
        );
        self.add_texture(
            "flame",
            TextureAtlasLayout::from_grid(UVec2::new(124, 54), 1, 12, None, None),
            11,
            layouts,
        );
    }

    /// Advances the gameplay group to ready after all recursive dependencies load.
    pub fn refresh_gameplay_state(&mut self, server: &AssetServer) -> GameplayAssetState {
        if self.gameplay_state == GameplayAssetState::Loading {
            self.gameplay_state = classify_handle_group(
                self.gameplay_handles.iter().map(|handle| handle_status(server, handle)),
            );
            if self.gameplay_state == GameplayAssetState::Failed {
                let failure = first_handle_failure(server, &self.gameplay_handles)
                    .unwrap_or_else(|| GAMEPLAY_ASSET_LOAD_FAILURE.to_string());
                error!("gameplay asset loading failed: {failure}");
                self.gameplay_error = Some(failure);
            }
        }
        self.gameplay_state
    }

    /// Returns the current deferred-group lifecycle for UI and tests.
    pub fn gameplay_state(&self) -> GameplayAssetState {
        self.gameplay_state
    }

    /// Returns the terminal gameplay loading error, when one was observed.
    pub fn gameplay_error(&self) -> Option<&str> {
        self.gameplay_error.as_deref()
    }

    fn load_gameplay_images(&mut self, server: &AssetServer, category: &str, names: &[&str]) {
        load_category(server, &mut self.images, &mut self.gameplay_handles, category, names);
    }

    fn load_gameplay_linear_image(&mut self, server: &AssetServer, name: &str, path: &str) {
        load_linear_image(server, &mut self.images, &mut self.gameplay_handles, name, path);
    }

    /// Load the blast atlas and destroyed globes with each renderer's alpha convention.
    pub(crate) fn load_combat_shared_images(&mut self, server: &AssetServer) {
        for (name, category) in
            [("explosion", "animations"), ("planet0", "planets"), ("moon0", "planets")]
        {
            let path = format!("images/{category}/{name}.basisu.ktx2");
            // Register both variants through the same loader settings: Bevy needs straight
            // alpha while egui's cinematic overlay needs premultiplied edge pixels.
            for ui in [false, true] {
                let handle: Handle<Image> = server
                    .load_builder()
                    .with_settings(|settings: &mut BasisTextureSettings| {
                        settings.ui_variant = true;
                        settings.linear_filtering = true;
                    })
                    .load(if ui {
                        format!("{path}#ui")
                    } else {
                        path.clone()
                    });
                self.gameplay_handles.push(handle.clone().untyped());
                if ui {
                    self.ui_images.insert(name.into(), handle);
                } else {
                    self.images.insert(name.into(), handle);
                }
            }
        }
    }

    /// Keeps straight alpha for Bevy and premultiplied alpha for the cinematic egui overlay.
    pub(crate) fn load_combat_result_images(&mut self, server: &AssetServer) {
        for name in ["victory", "defeat", "draw"] {
            let path = format!("images/bg/{name}.basisu.ktx2");
            for ui in [false, true] {
                let handle: Handle<Image> = server
                    .load_builder()
                    .with_settings(|settings: &mut BasisTextureSettings| {
                        settings.ui_variant = true;
                        settings.linear_filtering = true;
                    })
                    .load(if ui {
                        format!("{path}#ui")
                    } else {
                        path.clone()
                    });
                self.gameplay_handles.push(handle.clone().untyped());
                if ui {
                    self.ui_images.insert(name.to_string(), handle);
                } else {
                    self.images.insert(name.to_string(), handle);
                }
            }
        }
    }

    /// Inserts atlas metadata for an already requested image.
    fn add_texture(
        &mut self,
        name: &str,
        layout: TextureAtlasLayout,
        last_index: usize,
        layouts: &mut Assets<TextureAtlasLayout>,
    ) {
        self.textures.insert(
            name.to_string(),
            TextureInfo {
                image: self.image(name),
                atlas: TextureAtlas {
                    layout: layouts.add(layout),
                    index: 0,
                },
                last_index,
            },
        );
    }
}

impl FromWorld for WorldAssets {
    /// Requests only the fonts, background, controls, and audio needed before entering a game.
    fn from_world(world: &mut World) -> Self {
        let server = world.resource::<AssetServer>().clone();
        let mut layouts = world.resource_mut::<Assets<TextureAtlasLayout>>();
        let mut assets = Self {
            audio: HashMap::new(),
            fonts: HashMap::new(),
            images: HashMap::new(),
            ui_images: HashMap::new(),
            textures: HashMap::new(),
            menu_handles: Vec::new(),
            gameplay_handles: Vec::new(),
            gameplay_state: GameplayAssetState::Deferred,
            gameplay_error: None,
        };

        for name in ["ui-click", "message", "error", "music"] {
            load_audio(&server, &mut assets.audio, &mut assets.menu_handles, name);
        }
        for (name, path) in
            [("bold", "fonts/FiraSans-Bold.ttf"), ("medium", "fonts/FiraMono-Medium.ttf")]
        {
            let handle: Handle<Font> = server.load(path);
            assets.menu_handles.push(handle.clone().untyped());
            assets.fonts.insert(name.to_string(), handle);
        }
        load_category(&server, &mut assets.images, &mut assets.menu_handles, "bg", &["menu"]);
        load_category(
            &server,
            &mut assets.images,
            &mut assets.menu_handles,
            "ui",
            &["long button", "button", "button hover"],
        );
        assets.add_texture(
            "long button",
            TextureAtlasLayout::from_grid(UVec2::new(231, 25), 1, 2, None, None),
            1,
            &mut layouts,
        );
        assets
    }
}

/// Loads one Ogg handle and retains it in exactly one logical group.
fn load_audio(
    server: &AssetServer,
    audio: &mut HashMap<String, Handle<AudioSource>>,
    group: &mut Vec<UntypedHandle>,
    name: &str,
) {
    if audio.contains_key(name) {
        return;
    }
    let handle: Handle<AudioSource> = server.load(format!("audio/{name}.ogg"));
    group.push(handle.clone().untyped());
    audio.insert(name.to_string(), handle);
}

fn load_audio_alias(
    server: &AssetServer,
    audio: &mut HashMap<String, Handle<AudioSource>>,
    group: &mut Vec<UntypedHandle>,
    name: &str,
    source: &str,
) {
    if audio.contains_key(name) {
        return;
    }
    let handle = audio.get(source).cloned().unwrap_or_else(|| {
        let handle: Handle<AudioSource> = server.load(format!("audio/{source}.ogg"));
        group.push(handle.clone().untyped());
        handle
    });
    audio.insert(name.to_string(), handle);
}

/// Loads same-named KTX2 images from one source/runtime category.
fn load_category(
    server: &AssetServer,
    images: &mut HashMap<String, Handle<Image>>,
    group: &mut Vec<UntypedHandle>,
    category: &str,
    names: &[&str],
) {
    for name in names {
        load_category_image(server, images, group, category, name);
    }
}

/// Applies the shared generated-image path convention to one registry key.
fn load_category_image(
    server: &AssetServer,
    images: &mut HashMap<String, Handle<Image>>,
    group: &mut Vec<UntypedHandle>,
    category: &str,
    name: &str,
) {
    load_image(server, images, group, name, &category_image_path(category, name));
}

/// Returns the sole runtime path convention for generated image categories.
fn category_image_path(category: &str, name: &str) -> String {
    format!("images/{category}/{name}.basisu.ktx2")
}

/// Loads one deduplicated image and retains its strong handle for the group's lifetime.
fn load_image(
    server: &AssetServer,
    images: &mut HashMap<String, Handle<Image>>,
    group: &mut Vec<UntypedHandle>,
    name: &str,
    path: &str,
) {
    if images.contains_key(name) {
        return;
    }
    let handle: Handle<Image> = server.load(path.to_string());
    group.push(handle.clone().untyped());
    images.insert(name.to_string(), handle);
}

/// Loads artwork that is continuously scaled or rotated with smooth sampling.
fn load_linear_image(
    server: &AssetServer,
    images: &mut HashMap<String, Handle<Image>>,
    group: &mut Vec<UntypedHandle>,
    name: &str,
    path: &str,
) {
    if images.contains_key(name) {
        return;
    }
    let handle: Handle<Image> = server
        .load_builder()
        .with_settings(|settings: &mut BasisTextureSettings| settings.linear_filtering = true)
        .load(path.to_string());
    group.push(handle.clone().untyped());
    images.insert(name.to_string(), handle);
}

/// Applies the generated-image path convention to smoothly sampled artwork.
fn load_linear_category_image(
    server: &AssetServer,
    images: &mut HashMap<String, Handle<Image>>,
    group: &mut Vec<UntypedHandle>,
    category: &str,
    name: &str,
) {
    load_linear_image(server, images, group, name, &category_image_path(category, name));
}

/// Returns whether every strong handle and recursive dependency has completed loading.
fn handles_ready(server: &AssetServer, handles: &[UntypedHandle]) -> bool {
    !handles.is_empty()
        && handles.iter().all(|handle| server.is_loaded_with_dependencies(handle.id()))
}

/// Collapses per-handle load results while ensuring any failure wins over pending work.
fn classify_handle_group(
    statuses: impl IntoIterator<Item = HandleLoadStatus>,
) -> GameplayAssetState {
    let mut saw_handle = false;
    let mut all_ready = true;
    for status in statuses {
        saw_handle = true;
        match status {
            HandleLoadStatus::Failed => return GameplayAssetState::Failed,
            HandleLoadStatus::Pending => all_ready = false,
            HandleLoadStatus::Ready => {},
        }
    }
    if saw_handle && all_ready {
        GameplayAssetState::Ready
    } else {
        GameplayAssetState::Loading
    }
}

/// Converts Bevy's root and dependency states into the lifecycle used by the loading screen.
fn handle_status(server: &AssetServer, handle: &UntypedHandle) -> HandleLoadStatus {
    match server.get_load_states(handle.id()) {
        Some((LoadState::Failed(_), _, _))
        | Some((_, DependencyLoadState::Failed(_), _))
        | Some((_, _, RecursiveDependencyLoadState::Failed(_))) => HandleLoadStatus::Failed,
        Some((
            LoadState::Loaded,
            DependencyLoadState::Loaded,
            RecursiveDependencyLoadState::Loaded,
        )) => HandleLoadStatus::Ready,
        _ => HandleLoadStatus::Pending,
    }
}

/// Describes the first failed retained handle so missing packaged assets are actionable.
fn first_handle_failure(server: &AssetServer, handles: &[UntypedHandle]) -> Option<String> {
    handles.iter().find_map(|handle| {
        let (root, dependencies, recursive) = server.get_load_states(handle.id())?;
        let failure: &AssetLoadError = match (&root, &dependencies, &recursive) {
            (LoadState::Failed(error), _, _)
            | (_, DependencyLoadState::Failed(error), _)
            | (_, _, RecursiveDependencyLoadState::Failed(error)) => error,
            _ => return None,
        };
        let path = server
            .get_path(handle.id())
            .map_or_else(|| format!("{:?}", handle.id()), |path| path.to_string());
        Some(format!("Could not load asset `{path}`: {failure}"))
    })
}

#[cfg(test)]
#[path = "../../tests/core/assets.rs"]
mod tests;
