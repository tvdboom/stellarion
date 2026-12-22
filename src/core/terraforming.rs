//! Deterministic planet-wide transformation projects and their economics.

use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};

use crate::core::identity::PlayerId;
use crate::core::map::planet::{Planet, PlanetKind};
use crate::core::units::{buildings::Building, Unit};

/// A project committed by the owner at the Terraformer level available when ordered.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerraformingProject {
    /// Empire operating the conversion.
    pub owner: PlayerId,
    /// Desired planetary profile.
    pub target: PlanetKind,
    /// Planning turn in which the project was ordered.
    pub ordered_turn: u64,
    /// Completed level that determines the project's energy demand and duration.
    pub level: usize,
}

impl TerraformingProject {
    /// Resolutions needed to finish a project at this level.
    pub fn duration(level: usize) -> u64 {
        [4, 4, 3, 3, 2][level.clamp(1, Building::MAX_LEVEL) - 1]
    }

    /// Additional empire-grid demand each turn the project operates.
    pub fn energy_cost(level: usize) -> usize {
        [6, 5, 4, 3, 2][level.clamp(1, Building::MAX_LEVEL) - 1]
    }

    /// Turn on which the new planetary profile becomes authoritative.
    pub fn completion_turn(self) -> u64 {
        self.ordered_turn.saturating_add(Self::duration(self.level))
    }

    /// Whether this world still has the owner and infrastructure required for the project.
    pub fn can_continue(self, planet: &Planet) -> bool {
        !planet.is_destroyed
            && !planet.is_moon()
            && planet.owned == Some(self.owner)
            && planet.controlled == Some(self.owner)
            && planet.has(&Unit::Building(Building::Terraformer))
            && self.target != planet.kind
            && PlanetKind::PLANETS.contains(&self.target)
    }
}

/// Public, one-turn record used to replay the conversion of a planet's old appearance.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerraformingCompletion {
    /// Turn on which the conversion finished.
    pub turn: u64,
    /// Planning turn in which the project was ordered.
    pub ordered_turn: u64,
    /// Empire that completed the project.
    pub owner: PlayerId,
    /// Planet profile before the conversion.
    pub previous_kind: PlanetKind,
    /// Original planet artwork index for the reveal animation.
    pub previous_image: usize,
}

/// Advances a project after combat, before publishing the next planning turn.
pub(crate) fn advance_terraforming<R: Rng + ?Sized>(
    planet: &mut Planet,
    turn: u64,
    resource_factor: f32,
    rng: &mut R,
) {
    planet.terraforming_completion = None;
    let Some(project) = planet.terraforming else {
        return;
    };
    if !project.can_continue(planet) {
        planet.terraforming = None;
        return;
    }
    if project.completion_turn() > turn {
        return;
    }
    planet.terraforming_completion = Some(TerraformingCompletion {
        owner: project.owner,
        turn,
        ordered_turn: project.ordered_turn,
        previous_kind: planet.kind,
        previous_image: planet.image,
    });
    planet.kind = project.target;
    planet.resources = project.target.resource_yields(resource_factor, rng);
    planet.temperature = project.target.temperature_with_rng(rng);
    let images = project.target.indices();
    planet.image = images[rng.random_range(0..images.len())];
    planet.terraforming = None;
}
