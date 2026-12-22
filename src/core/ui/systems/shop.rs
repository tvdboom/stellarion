//! Shop panels for the game interface.

use super::*;

use crate::core::combat::plan::CombatTactic;
use crate::core::constants::{PS_OVERLOAD_BONUS_PERCENT_PER_LEVEL, PS_OVERLOAD_ENERGY_COST};
use crate::core::map::planet::ShieldOverloadState;
use crate::core::orders::conversion_output;
use crate::core::terraforming::TerraformingProject;
use crate::core::ui::utils::sized_image_tile_button;
use crate::core::units::buildings::FleetWithdrawal;
use crate::core::units::operations::{
    mine_building, MineMode, SenatePolicy, SenateSupport, SpaceDockMode,
};

const TACTIC_AFFINITY_TITLE: &str = "Tactic Affinity";
const TACTIC_AFFINITY_DESCRIPTION: &str = "How well this unit fits each tactic. Against a \
    tactic it counters, a fleet gains up to 15% weapon damage, scaled by its affinity.";
const COST_IMAGE_SIZE: egui::Vec2 = egui::vec2(50.0, 35.0);

/// Formats the resource output confirmed by a laboratory conversion.
pub(super) fn conversion_success_message(gain: usize, resource: ResourceName) -> MessageMsg {
    MessageMsg::info(format!("Gained {} {}.", format_thousands(gain), resource.to_name()))
}

/// Warns only when a proposed unit changes a balanced grid into an energy shortage.
pub(super) fn energy_shortage_warning(energy: EnergyGrid, added: EnergyGrid) -> Option<MessageMsg> {
    let after = EnergyGrid {
        supply: energy.supply.saturating_add(added.supply),
        demand: energy.demand.saturating_add(added.demand),
    };
    (after.balance() < energy.balance() && energy.balance() >= 0 && after.balance() < 0)
        .then(|| MessageMsg::warning("Next turn: Energy shortage."))
}

/// Returns the capacity summary relevant to the active shop category.
pub(super) fn shop_capacity_summary(
    shop: Shop,
    planet: &Planet,
    senate: SenateSupport,
) -> Option<(&'static str, usize, usize)> {
    match (shop, planet.is_moon()) {
        (Shop::Buildings, true) => Some(("Fields", planet.fields_consumed(), planet.max_fields())),
        (Shop::Fleet, false) => {
            Some(("Production", planet.fleet_production(), senate.fleet_capacity(planet)))
        },
        (Shop::Defenses, false) => {
            Some(("Production", planet.battery_production(), senate.defense_capacity(planet)))
        },
        (Shop::Buildings | Shop::Orbitals | Shop::Fleet | Shop::Defenses, _) => None,
    }
}

/// Draws one compact image tile used by building-specific controls.
fn image_tile_button(ui: &mut Ui, image: egui::TextureId, selected: bool) -> Response {
    sized_image_tile_button(ui, image, selected, egui::vec2(74.0, 50.0))
}

/// Draws one resource selection tile.
fn resource_tile_button(
    ui: &mut Ui,
    images: &ImageIds,
    focus: Option<ResourceName>,
    selected: bool,
) -> Response {
    let image = focus
        .map_or_else(|| images.get("no focus"), |resource| images.get(resource.to_lowername()));
    image_tile_button(ui, image, selected)
}

/// Draws the large explanation shared by compact unit-stat rows.
pub(super) fn draw_stat_hover(ui: &mut Ui, stat: &CombatStats, images: &ImageIds) {
    draw_attribute_hover(ui, &stat.to_lowername(), &stat.to_name(), stat.description(), images);
}

fn draw_attribute_hover(
    ui: &mut Ui,
    image: &str,
    title: &str,
    description: &str,
    images: &ImageIds,
) {
    ui.set_width(500.);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.add_image(images.get(image), [130., 90.]);
        });
        ui.vertical(|ui| {
            ui.label(title);
            ui.separator();
            ui.small(description);
        });
    });
}

/// Draws one unit stat cell at the width used by its containing layout.
fn draw_unit_stat_cell(
    ui: &mut Ui,
    unit: &Unit,
    stat: &CombatStats,
    images: &ImageIds,
    width: f32,
) -> Response {
    draw_unit_stat_cell_on_world(ui, unit, stat, images, width, false)
}

fn draw_unit_stat_cell_on_world(
    ui: &mut Ui,
    unit: &Unit,
    stat: &CombatStats,
    images: &ImageIds,
    width: f32,
    is_moon: bool,
) -> Response {
    // Reserve the icon height before layout so later cells keep the same vertical center.
    ui.allocate_ui_with_layout(
        egui::vec2(width, 45.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.style_mut().interaction.selectable_labels = true;
            ui.add_image(images.get(stat.to_lowername()), [70., 45.]);
            ui.label(
                RichText::new(unit.get_stat_on_world(stat, is_moon)).text_style(TextStyle::Body),
            )
            .on_hover_cursor(CursorIcon::Default);
        },
    )
    .response
    .on_hover_ui(|ui| draw_stat_hover(ui, stat, images))
}

/// Keeps stat rows and special choices equally inset from their section separators.
fn draw_unit_hover_section<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        ui.separator();
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(0, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                contents(ui)
            })
            .inner
    })
    .inner
}

/// Shows every tactic in combat-model order, including zero fits for otherwise eligible units.
fn draw_unit_tactic_affinities(ui: &mut Ui, unit: Unit, images: &ImageIds) {
    let affinities = CombatTactic::ALL.map(|tactic| (tactic, tactic.affinity(unit)));
    if affinities.iter().all(|(_, fit)| *fit == 0) {
        return;
    }
    draw_unit_hover_section(ui, |ui| {
        ui.small(TACTIC_AFFINITY_TITLE).on_hover_ui(|ui| {
            draw_attribute_hover(
                ui,
                "tactic affinity",
                TACTIC_AFFINITY_TITLE,
                TACTIC_AFFINITY_DESCRIPTION,
                images,
            );
        });
        // Match the breathing room below the Rapid Fire heading.
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            let cell_width = ((ui.available_width() - 5.0 * 6.0) / 6.0).clamp(1.0, 45.0);
            ui.spacing_mut().item_spacing.x =
                ((ui.available_width() - 6.0 * cell_width) / 5.0).max(0.0);
            let icon_size = cell_width;
            let font = TextStyle::Small.resolve(ui.style());
            let label_width = ui
                .painter()
                .layout_no_wrap("100%".to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x;
            // Font hinting can add a pixel when scaled down in a narrow tooltip.
            let font_size = font.size * ((cell_width - 2.0).max(1.0) / label_width).min(1.0);
            for (tactic, fit) in affinities {
                ui.allocate_ui_with_layout(
                    egui::vec2(
                        cell_width,
                        icon_size + 4.0 + ui.text_style_height(&TextStyle::Small),
                    ),
                    Layout::top_down(Align::Center),
                    |ui| {
                        ui.add_image(images.get(tactic.image_key()), [icon_size; 2]);
                        ui.label(
                            RichText::new(format!("{fit}%"))
                                .size(font_size)
                                .color(battle_plan_controls::affinity_color(fit)),
                        );
                    },
                )
                .response
                .on_hover_small(tactic.name());
            }
        });
    });
}

/// Draws one full-width unit stat row.
fn draw_unit_stat(ui: &mut Ui, unit: &Unit, stat: CombatStats, images: &ImageIds) -> Response {
    draw_unit_hover_section(ui, |ui| draw_unit_stat_cell(ui, unit, &stat, images, 180.))
}

/// Draws a building's Spy intelligence requirement.
pub(super) fn draw_intelligence_stat(ui: &mut Ui, unit: &Unit, images: &ImageIds) -> Response {
    draw_unit_stat(ui, unit, CombatStats::Intelligence, images)
}

/// Draws production, intelligence, and range in orbital hover-panel order.
pub(super) fn draw_orbital_stats(
    ui: &mut Ui,
    unit: &Unit,
    images: &ImageIds,
) -> (Response, Response, Response) {
    draw_unit_hover_section(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.;
            let production = draw_unit_stat_cell(ui, unit, &CombatStats::Production, images, 150.);
            let intelligence =
                draw_unit_stat_cell(ui, unit, &CombatStats::Intelligence, images, 150.);
            let range = draw_unit_stat_cell(ui, unit, &CombatStats::Range, images, 150.);
            (production, intelligence, range)
        })
        .inner
    })
}

/// Draws intelligence and per-level range for a lunar building.
pub(super) fn draw_moon_building_stats(
    ui: &mut Ui,
    unit: &Unit,
    images: &ImageIds,
) -> (Response, Response) {
    draw_unit_hover_section(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.;
            let intelligence = draw_unit_stat_cell_on_world(
                ui,
                unit,
                &CombatStats::Intelligence,
                images,
                150.,
                true,
            );
            // Lunar buildings have no production stat, but their intelligence and range
            // still occupy the outer cells of the standard three-column stat row.
            ui.allocate_space(egui::vec2(150., 45.));
            let range =
                draw_unit_stat_cell_on_world(ui, unit, &CombatStats::Range, images, 150., true);
            (intelligence, range)
        })
        .inner
    })
}

/// Draws the unit hover interface and emits any resulting local actions.
pub(super) fn draw_unit_hover(
    ui: &mut Ui,
    unit: &Unit,
    count: usize,
    brief: bool,
    state: &mut UiState,
    player: &mut Player,
    planet: &mut Planet,
    solar_band: Option<SolarBand>,
    senate: &mut SenateSupport,
    senate_queues_fit: [bool; 2],
    pending: &mut PendingTurnCommands,
    message: &mut MessageWriter<MessageMsg>,
    msg: Option<String>,
    images: &ImageIds,
) {
    ui.horizontal(|ui| {
        ui.set_width(700.);

        ui.vertical(|ui| {
            ui.add_image(images.get(unit.to_lowername()), [200.; 2]);
        });
        ui.vertical(|ui| {
            ui.label(unit.to_name());
            if let Unit::Building(building) = unit {
                if (player.owns(planet) || player.controls(planet))
                    && planet.sabotage.is_disabled(*building)
                {
                    ui.colored_label(
                        Color32::RED,
                        RichText::new("Disabled by sabotage for this planning turn.").small(),
                    );
                }
            }

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;

                for resource in ResourceName::iter() {
                    let price = unit.price().get(&resource);
                    ui.add_image(images.get(resource.to_lowername()), COST_IMAGE_SIZE);
                    ui.label(price.to_string());
                    ui.add_space(30.);
                }

                let energy = EnergyGrid::for_operating_unit(planet, *unit, solar_band);
                if unit.is_building() || energy != EnergyGrid::default() {
                    ui.add_image(images.get("energy"), COST_IMAGE_SIZE);
                    ui.label(if energy.supply > 0 {
                        format!("+{}", energy.supply)
                    } else {
                        energy.demand.to_string()
                    });
                }
            });

            if msg.is_some() || !brief {
                ui.add_space(8.);
                if let Some(msg) = msg {
                    ui.colored_label(Color32::RED, RichText::new(msg).small());
                }
                if !brief {
                    ui.small(unit.description());
                }
            }

            ui.spacing_mut().item_spacing.y = 0.;
            ui.add_space(4.);

            if !brief && !unit.is_building() {
                draw_unit_hover_section(ui, |ui| {
                    let is_space_dock = *unit == Unit::space_dock();
                    let mut has_stat_row = false;
                    for (i, row) in CombatStats::iter()
                        .filter(|stat| match stat {
                            CombatStats::Hull | CombatStats::Shield | CombatStats::Damage => true,
                            CombatStats::Production => !unit.is_orbital() || is_space_dock,
                            CombatStats::Intelligence | CombatStats::Range => is_space_dock,
                            CombatStats::Speed | CombatStats::FuelConsumption => !is_space_dock,
                            CombatStats::RapidFire => false,
                        })
                        .collect::<Vec<CombatStats>>()
                        .chunks(3)
                        .enumerate()
                    {
                        if i == 0 || row.iter().any(|s| unit.get_stat(s) != "---") {
                            if has_stat_row {
                                ui.add_space(12.);
                            }
                            egui::Grid::new(ui.auto_id_with(format!("row_{:?}", row[0])))
                                .spacing([20., 0.])
                                .striped(false)
                                .show(ui, |ui| {
                                    for stat in row {
                                        draw_operating_unit_stat_cell(
                                            ui, unit, stat, images, planet,
                                        );
                                    }
                                });
                            has_stat_row = true;
                        }
                    }
                });
            }

            let section_spacing = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.;

            if !brief {
                if unit.is_orbital() && !unit.is_defense() {
                    let _ = draw_orbital_stats(ui, unit, images);
                } else if unit.is_building() && planet.is_moon() {
                    let _ = draw_moon_building_stats(ui, unit, images);
                } else if unit.is_building() {
                    let _ = draw_intelligence_stat(ui, unit, images);
                }
            }

            if count > 0 {
                if let Unit::Building(building) = unit {
                    if let Some(resource) = building.mined_resource() {
                        draw_unit_hover_section(ui, |ui| {
                            draw_mine_mode(ui, planet, resource, pending, images);
                        });
                    }
                }
                if *unit == Unit::Building(Building::Recycler) {
                    draw_unit_hover_section(ui, |ui| {
                        draw_recycler_focus(ui, planet, pending, images);
                    });
                } else if *unit == Unit::Building(Building::Senate) {
                    draw_unit_hover_section(ui, |ui| {
                        draw_senate_policy(ui, planet, pending, images, senate, senate_queues_fit);
                    });
                }
            }

            if *unit == Unit::Building(Building::Laboratory) && count > 0 {
                draw_unit_hover_section(ui, |ui| {
                    let (from, to) = &mut state.lab;

                    if from == to {
                        *to = from.next(None);
                    }

                    ui.small("Convert resources");
                    ui.add_space(6.);

                    ui.horizontal(|ui| {
                        let response = resource_tile_button(ui, images, Some(*from), false)
                            .on_hover_small_ext("Click to cycle over resources.");

                        if response.clicked() {
                            *from = from.next(Some(*to));
                        } else if response.secondary_clicked() {
                            *from = from.prev(Some(*to));
                        }

                        ui.style_mut().drag_value_text_style = TextStyle::Body;
                        ui.spacing_mut().interact_size.x = 60.;
                        ui.spacing_mut().button_padding = egui::Vec2::new(6., 6.);
                        ui.add(
                            egui::DragValue::new(&mut state.lab_amount)
                                .speed(100)
                                .range(0..=player.resources.get(from)),
                        );
                        let gain = conversion_output(state.lab_amount, count);

                        let (rect, mut response) =
                            ui.allocate_exact_size([32.; 2].into(), Sense::click());

                        let image = if response.hovered() && !response.is_pointer_button_down_on() {
                            images.get("convert hover")
                        } else {
                            images.get("convert")
                        };

                        ui.add_image_painter(image, rect);

                        response = response
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_small_ext(format!(
                                "Convert {} {} into {} {}.",
                                state.lab_amount,
                                from.to_name(),
                                gain,
                                to.to_name()
                            ));

                        if response.clicked()
                            && state.lab_amount > 0
                            && state.lab_amount <= player.resources.get(from)
                            && pending.push(TurnCommand::ConvertResources {
                                planet_id: planet.id,
                                from: *from,
                                to: *to,
                                amount: state.lab_amount,
                            })
                        {
                            // Confirm the control immediately; the informational toast adds its
                            // separate notification cue when it reports the gained resource.
                            set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                            let source = player.resources.get_mut(from);
                            *source = source.saturating_sub(state.lab_amount);
                            let destination = player.resources.get_mut(to);
                            *destination = destination.saturating_add(gain);
                            message.write(conversion_success_message(gain, *to));
                        }

                        ui.label(gain.to_string());

                        let response = resource_tile_button(ui, images, Some(*to), false)
                            .on_hover_small_ext("Click to cycle over resources.");

                        if response.clicked() {
                            *to = to.next(Some(*from));
                        } else if response.secondary_clicked() {
                            *to = to.prev(Some(*from));
                        }
                    });
                });
            } else if *unit == Unit::Building(Building::Terraformer)
                && count > 0
                && planet.terraforming.is_none()
                && player.owns(planet)
                && player.controls(planet)
            {
                draw_unit_hover_section(ui, |ui| {
                    draw_terraforming_project(ui, planet, player, pending, images);
                });
                if planet.terraforming.is_some() {
                    state.planet_selected = None;
                    state.focus_planet = Some(planet.id);
                    state.to_selected = true;
                }
            } else if *unit == Unit::Building(Building::ColonialAdministration)
                && count > 0
                && player.owns(planet)
                && player.home_planet != planet.id
            {
                draw_unit_hover_section(ui, |ui| {
                    draw_fleet_withdrawal(ui, planet, pending, images);
                });
            } else if *unit == Unit::Building(Building::PlanetaryShield) && count > 0 {
                draw_unit_hover_section(ui, |ui| {
                    draw_planetary_shield_overload(ui, planet, pending, count);
                });
            } else if *unit == Unit::Building(Building::CommandRelay)
                && (count > 0 || planet.buy.contains(unit))
            {
                draw_unit_hover_section(ui, |ui| {
                    draw_command_relay_toggle(ui, planet, pending);
                });
            }

            ui.spacing_mut().item_spacing.y = section_spacing;

            let rapid_fire = if brief {
                HashMap::new()
            } else {
                unit.rapid_fire()
            };
            if !rapid_fire.is_empty() {
                draw_unit_hover_section(ui, |ui| {
                    ui.small(CombatStats::RapidFire.to_name())
                        .on_hover_ui(|ui| draw_stat_hover(ui, &CombatStats::RapidFire, images));

                    egui::Grid::new("rapid_fire").spacing([10., 10.]).striped(false).show(
                        ui,
                        |ui| {
                            for (index, (rf_unit, rf)) in Unit::iter()
                                .filter_map(|u| rapid_fire.get(&u).map(|rf| (u, rf)))
                                .enumerate()
                            {
                                ui.horizontal(|ui| {
                                    ui.set_width(115.);
                                    ui.spacing_mut().item_spacing.x = 8.;

                                    ui.add_image(images.get(rf_unit.to_lowername()), [45., 45.]);
                                    ui.small(format!("{}%", rf));
                                })
                                .response
                                .on_hover_small(rf_unit.to_name());

                                if (index + 1) % 4 == 0 {
                                    ui.end_row();
                                }
                            }
                        },
                    );
                });
            }

            if !brief {
                draw_unit_tactic_affinities(ui, *unit, images);
            }

            if *unit == Unit::space_dock() && count > 0 {
                draw_unit_hover_section(ui, |ui| {
                    draw_space_dock_mode(ui, planet, pending, images, *senate);
                });
            }
        });
    });
}

pub(super) fn draw_terraforming_project(
    ui: &mut Ui,
    planet: &mut Planet,
    player: &mut Player,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
) {
    let level = planet.army.amount(&Unit::Building(Building::Terraformer)).min(Building::MAX_LEVEL);
    if level == 0 || planet.terraforming.is_some() {
        return;
    }
    ui.add_enabled_ui(pending.can_accept_commands(), |ui| {
        ui.horizontal_wrapped(|ui| {
            for target in PlanetKind::PLANETS.into_iter().filter(|target| *target != planet.kind) {
                let response = image_tile_button(ui, images.get(target.to_lowername()), false);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        false,
                        target.to_name(),
                    )
                });
                let hover = |ui: &mut Ui| draw_terraforming_target_hover(ui, target, level, images);
                let response = response.on_hover_ui(hover).on_disabled_hover_ui(hover);
                if response.clicked()
                    && pending.push(TurnCommand::StartTerraforming {
                        planet_id: planet.id,
                        target,
                    })
                {
                    planet.terraforming = Some(TerraformingProject {
                        owner: player.id,
                        target,
                        ordered_turn: pending.turn,
                        level,
                    });
                    set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                    break;
                }
            }
        });
    });
}

fn draw_terraforming_target_hover(
    ui: &mut Ui,
    target: PlanetKind,
    level: usize,
    images: &ImageIds,
) {
    ui.set_max_width(320.0);
    ui.label(RichText::new(target.to_name()).strong().size(18.0));
    ui.separator();
    ui.small(target.description());
    ui.add_space(6.0);
    let icon_size = COST_IMAGE_SIZE;
    let row_height = icon_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), row_height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (energy_rect, _) = ui.allocate_exact_size(icon_size, Sense::hover());
            paint_bordered_resource_image(ui, images.get("energy"), energy_rect, 2.0);
            ui.label(TerraformingProject::energy_cost(level).to_string());
            ui.add_space(16.0);
            let (turn_rect, _) = ui.allocate_exact_size(icon_size, Sense::hover());
            paint_bordered_resource_image(ui, images.get("turn"), turn_rect, 2.0);
            ui.label(TerraformingProject::duration(level).to_string());
        },
    );
}

#[cfg(test)]
#[path = "../../../../tests/core/ui_unit_affinity.rs"]
mod affinity_tests;

/// Displays the selected Dock statistics in its normal unit tooltip.
fn draw_operating_unit_stat_cell(
    ui: &mut Ui,
    unit: &Unit,
    stat: &CombatStats,
    images: &ImageIds,
    planet: &Planet,
) {
    let value = if *unit == Unit::space_dock() {
        match stat {
            CombatStats::Hull => Some(planet.unit_hull(*unit)),
            CombatStats::Shield => Some(planet.unit_shield(*unit)),
            CombatStats::Damage => Some(planet.unit_damage(*unit)),
            _ => None,
        }
    } else {
        None
    };
    if let Some(value) = value {
        ui.horizontal(|ui| {
            ui.set_width(150.);
            ui.add_image(images.get(stat.to_lowername()), [70., 45.]);
            ui.label(value.to_string());
        })
        .response
        .on_hover_ui(|ui| draw_stat_hover(ui, stat, images));
    } else {
        draw_unit_stat_cell(ui, unit, stat, images, 150.);
    }
}

/// Draws one mine's independent operation and compulsory recovery state.
pub(super) fn draw_mine_mode(
    ui: &mut Ui,
    planet: &mut Planet,
    resource: ResourceName,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
) {
    let level = planet.army.amount(&Unit::Building(mine_building(resource)));
    if level == 0 {
        return;
    }
    let recovering = planet.operations.mine(resource).recovering;
    let can_accept_commands = pending.can_accept_commands();
    ui.small("Extraction mode");
    ui.add_space(6.);
    ui.add_enabled_ui(can_accept_commands && !recovering, |ui| {
        ui.horizontal_wrapped(|ui| {
            for mode in MineMode::ALL {
                let selected = planet.operations.mine(resource).mode == mode;
                let response = image_tile_button(ui, images.get(mode.image()), selected);
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, mode.label()));
                let hover = |ui: &mut Ui| {
                    ui.small(match mode {
                        MineMode::Normal => "Normal: 100% output at 1 energy per level.",
                        MineMode::Intensive => "Intensive: 150% output at 3 energy per level. Automatically suspended next turn.",
                        MineMode::Suspended => "Suspended: 0% output at no energy cost.",
                    });
                    if recovering {
                        ui.small("Recovery: suspended for this entire turn.");
                    } else if !can_accept_commands {
                        ui.small("Loading turn orders; wait before changing this choice.");
                    }
                };
                let response = response.on_hover_ui(hover).on_disabled_hover_ui(hover);
                if response.clicked() && !selected && pending.push(TurnCommand::SetMineMode { planet_id: planet.id, resource, mode }) {
                    planet.operations.mine_mut(resource).mode = mode;
                    set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                }
            }
        });
    });
}

/// Uses resource selection tiles for bulk and selective recovery.
pub(super) fn draw_recycler_focus(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
) {
    if !planet.has(&Unit::Building(Building::Recycler)) {
        return;
    }
    ui.small("Recovery focus");
    ui.add_space(6.);
    ui.add_enabled_ui(pending.can_accept_commands(), |ui| {
        ui.horizontal_wrapped(|ui| {
            for resource in [None, Some(ResourceName::Metal), Some(ResourceName::Crystal), Some(ResourceName::Deuterium)] {
                let selected = planet.operations.recycler_focus == resource;
                let label = resource.map_or_else(|| "Bulk".to_string(), |resource| format!("Selective {}", resource.to_name()));
                let response = resource_tile_button(ui, images, resource, selected);
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, &label));
                let hover = |ui: &mut Ui| {
                    ui.small(resource.map_or_else(|| "Bulk: recover the normal mixture of all three resources.".to_string(), |resource| format!("Selective {}: recover 150% of its normal haul, with no other resources.", resource.to_name())));
                };
                let response = response.on_hover_ui(hover).on_disabled_hover_ui(hover);
                if response.clicked() && !selected && pending.push(TurnCommand::SetRecyclerFocus { planet_id: planet.id, resource }) {
                    planet.operations.recycler_focus = resource;
                    set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                }
            }
        });
    });
}

/// Draws the Space Dock's mutually exclusive modes and remaining commitment.
pub(super) fn draw_space_dock_mode(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
    senate: SenateSupport,
) {
    if !planet.has(&Unit::space_dock()) {
        return;
    }
    let remaining = planet.operations.space_dock_locked_until.saturating_sub(pending.turn);
    let can_accept_commands = pending.can_accept_commands();
    ui.small("Space Dock mode");
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        for (mode, label, image, tooltip) in [
            (
                SpaceDockMode::Industrial,
                "Industrial",
                "dock industrial",
                "Industrial: +5 fleet production.",
            ),
            (SpaceDockMode::Bastion, "Bastion", "dock bastion", "Bastion: +50% combat strength."),
        ] {
            let selected = planet.operations.space_dock == mode;
            let production_fits = planet.fleet_production()
                <= planet
                    .max_fleet_production_in_mode(mode)
                    .saturating_add(senate.bonus(planet, SenatePolicy::Expansion));
            ui.add_enabled_ui(
                can_accept_commands && (selected || remaining == 0 && production_fits),
                |ui| {
                    let response = image_tile_button(ui, images.get(image), selected);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            selected,
                            label,
                        )
                    });
                    let hover = |ui: &mut Ui| {
                        ui.small(tooltip);
                        if remaining > 0 {
                            ui.small(format!("Committed for {remaining} more turn(s)."));
                        } else {
                            ui.small("The final selection becomes fixed for the next 3 turns.");
                        }
                        if !production_fits {
                            ui.small("Queued ships require Industrial production.");
                        }
                        if !can_accept_commands {
                            ui.small("Loading turn orders; wait before changing this choice.");
                        }
                    };
                    let response = response.on_hover_ui(hover).on_disabled_hover_ui(hover);
                    if response.clicked()
                        && !selected
                        && pending.push(TurnCommand::SetSpaceDockMode {
                            planet_id: planet.id,
                            mode,
                        })
                    {
                        planet.operations.space_dock = mode;
                        planet.operations.space_dock_selection_pending = true;
                        set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                    }
                },
            );
        }
    });
}

/// Draws image-only Senate choices; the projected empire queues constrain both policies.
pub(super) fn draw_senate_policy(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
    senate: &mut SenateSupport,
    queues_fit: [bool; 2],
) {
    if !planet.has(&Unit::Building(Building::Senate)) {
        return;
    }
    let remaining = planet.operations.senate_locked_until.saturating_sub(pending.turn);
    let can_accept = pending.can_accept_commands();
    ui.small("Senate policy");
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        for (index, policy) in SenatePolicy::ALL.into_iter().enumerate() {
            let selected = planet.operations.senate == policy;
            let proposed = SenateSupport { policy, ..*senate };
            let production_fits = queues_fit[index]
                && planet.fleet_production() <= proposed.fleet_capacity(planet)
                && planet.battery_production() <= proposed.defense_capacity(planet);
            ui.add_enabled_ui(can_accept && (selected || remaining == 0 && production_fits), |ui| {
                let response = image_tile_button(ui, images.get(policy.image()), selected);
                response.widget_info(|| egui::WidgetInfo::selected(
                    egui::WidgetType::Button, ui.is_enabled(), selected, policy.label(),
                ));
                let hover = |ui: &mut Ui| {
                    let (bonus, category) = match policy {
                        SenatePolicy::Expansion => (2, "fleet"),
                        SenatePolicy::Consolidation => (5, "defense"),
                    };
                    ui.small(format!("{}: +{bonus} {category} production per completed Senate level on every planet.", policy.label()));
                    if remaining > 0 {
                        let turns = if remaining == 1 { "turn" } else { "turns" };
                        ui.small(format!("Committed for {remaining} more {turns}."));
                    } else {
                        ui.small("The final selection becomes fixed for the next 3 turns.");
                    }
                    if !production_fits {
                        ui.small("Queued units on a planet require the current Senate production bonus.");
                    }
                    if !can_accept {
                        ui.small("Loading turn orders. Wait before changing this choice.");
                    }
                };
                let response = response.on_hover_ui(hover).on_disabled_hover_ui(hover);
                if response.clicked() && !selected && pending.push(TurnCommand::SetSenatePolicy { planet_id: planet.id, policy }) {
                    planet.operations.senate = policy;
                    planet.operations.senate_selection_pending = true;
                    senate.policy = policy;
                    set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                }
            });
        }
    });
}

/// Draws one toggle whose compact label and switch share the same action.
fn labeled_toggle(ui: &mut Ui, label: &str, active: &mut bool) -> Response {
    ui.horizontal(|ui| {
        let label = ui
            .add(egui::Label::new(RichText::new(label).small()).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::PointingHand);
        if label.clicked() {
            *active = !*active;
            set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
        }
        ui.add(toggle(active));
    })
    .response
}

/// Draws the activation toggle exposed by a completed Command Relay's hover panel.
pub(super) fn draw_command_relay_toggle(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
) {
    let mut active = planet.command_relay_active;
    labeled_toggle(ui, "Enable deception:", &mut active).on_hover_small(
        "When active, the Relay diverts undersized enemy Spy missions before combat, returning \
        their Probes safely with a false report of an empty planet. When inactive, Spy missions \
        gather intelligence normally.",
    );
    if active != planet.command_relay_active
        && pending.push(TurnCommand::SetCommandRelay {
            planet_id: planet.id,
            active,
        })
    {
        planet.command_relay_active = active;
        set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
    }
}

/// Draws the overload toggle exposed by a completed Planetary Shield's hover panel.
pub(super) fn draw_planetary_shield_overload(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
    level: usize,
) {
    let cooling_down = planet.shield_overload == ShieldOverloadState::Cooldown;
    ui.add_enabled_ui(pending.can_accept_commands() && !cooling_down, |ui| {
        let mut active = planet.shield_overload.is_overloaded();
        labeled_toggle(
            ui,
            match planet.shield_overload {
                ShieldOverloadState::Ready | ShieldOverloadState::Overloaded => "Overload:",
                ShieldOverloadState::Cooldown => "Shield cooling down:",
            },
            &mut active,
        )
        .on_hover_small(format!(
            "Overload for the next turn: +{}% shield strength and +{} Energy demand. After \
                use, the shield must cool down for one turn.",
            level.saturating_mul(PS_OVERLOAD_BONUS_PERCENT_PER_LEVEL),
            PS_OVERLOAD_ENERGY_COST,
        ));
        if active != planet.shield_overload.is_overloaded()
            && pending.push(TurnCommand::SetPlanetaryShieldOverload {
                planet_id: planet.id,
                active,
            })
        {
            planet.shield_overload = if active {
                ShieldOverloadState::Overloaded
            } else {
                ShieldOverloadState::Ready
            };
            set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
        }
    });
}

/// Draws one withdrawal stance using the shared building-control tile style.
fn fleet_withdrawal_button(
    ui: &mut Ui,
    images: &ImageIds,
    withdrawal: FleetWithdrawal,
    selected: bool,
) -> Response {
    let image = match withdrawal {
        FleetWithdrawal::Off => "no focus",
        FleetWithdrawal::Losses75 => "withdrawal 75",
        FleetWithdrawal::Losses50 => "withdrawal 50",
        FleetWithdrawal::Losses25 => "withdrawal 25",
        FleetWithdrawal::Immediate => "withdrawal immediate",
    };
    let response = image_tile_button(ui, images.get(image), selected);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            selected,
            withdrawal.label(),
        )
    });
    response.on_hover_small(match withdrawal {
        FleetWithdrawal::Off => "Turn off withdrawal.",
        FleetWithdrawal::Losses75 => "Withdraw after losing 75% of fleet strength.",
        FleetWithdrawal::Losses50 => "Withdraw after losing 50% of fleet strength.",
        FleetWithdrawal::Losses25 => "Withdraw after losing 25% of fleet strength.",
        FleetWithdrawal::Immediate => "Immediate withdrawal.",
    })
}

/// Draws the withdrawal orders unlocked by a completed Colonial Administration.
pub(super) fn draw_fleet_withdrawal(
    ui: &mut Ui,
    planet: &mut Planet,
    pending: &mut PendingTurnCommands,
    images: &ImageIds,
) {
    let administration = Unit::Building(Building::ColonialAdministration);
    let level = planet.army.amount(&administration);
    if level == 0 {
        return;
    }

    ui.add_enabled_ui(pending.can_accept_commands(), |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
        ui.small("Fleet withdrawal");
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for withdrawal in FleetWithdrawal::ALL {
                if level < withdrawal.minimum_level() {
                    continue;
                }

                let selected = planet.fleet_withdrawal == withdrawal;
                let response = fleet_withdrawal_button(ui, images, withdrawal, selected);
                if response.clicked()
                    && !selected
                    && pending.push(TurnCommand::SetFleetWithdrawal {
                        planet_id: planet.id,
                        withdrawal,
                    })
                {
                    planet.fleet_withdrawal = withdrawal;
                    set_ui_sound(ui.ctx(), Some(SoundEffect::Button));
                }
            }
        });
    });
}

/// Draws the shop interface and emits any resulting local actions.
pub(super) fn draw_shop(
    ui: &mut Ui,
    state: &mut UiState,
    settings: &Settings,
    player: &mut Player,
    planet: &mut Planet,
    solar_band: Option<SolarBand>,
    mut next_turn_energy: EnergyGrid,
    senate_level_limit: usize,
    mut senate: SenateSupport,
    senate_queues_fit: [bool; 2],
    pending: &mut PendingTurnCommands,
    message: &mut MessageWriter<MessageMsg>,
    images: &ImageIds,
) {
    if planet.terraforming.is_some() {
        return;
    }
    ui.spacing_mut().item_spacing = emath::Vec2::new(4., 4.);

    ui.add_space(4.);

    if planet.is_moon() && matches!(state.shop, Shop::Orbitals | Shop::Defenses) {
        state.shop = Shop::default();
    }

    ui.horizontal(|ui| {
        ui.add_space(20.);
        if ui
            .add_sized([26., 24.], egui::Button::new(RichText::new("‹").size(19.)).frame(false))
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
        {
            state.shop = state.shop.previous(planet.is_moon());
        }

        ui.add_image(images.get(state.shop.to_lowername()), [20., 20.]);
        ui.small(state.shop.to_name());

        if ui
            .add_sized([26., 24.], egui::Button::new(RichText::new("›").size(19.)).frame(false))
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
        {
            state.shop = state.shop.next(planet.is_moon());
        }

        if let Some((label, current, max)) = shop_capacity_summary(state.shop, planet, senate) {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.add_space(45.);
                ui.small(format!("{label}: {current}/{max}"));
            });
        }
    });

    let units = match state.shop {
        Shop::Buildings => {
            Unit::buildings_for_world(planet.is_moon(), planet.id == player.home_planet)
        },
        Shop::Orbitals => Unit::orbitals(),
        Shop::Fleet => Unit::ships(),
        Shop::Defenses => {
            Unit::defenses().into_iter().filter(|unit| *unit != Unit::space_dock()).collect()
        },
    };

    ui.add_space(10.);

    for row in units.chunks(5) {
        ui.horizontal(|ui| {
            ui.add_space(25.);

            for unit in row {
                let count = planet.army.amount(unit);
                let bought = planet.buy.iter().filter(|u| *u == unit).count();

                let purchase = purchase_limit(player, planet, *unit, senate_level_limit, senate);
                let limit = purchase.as_ref().copied().unwrap_or(0);
                ui.add_enabled_ui(limit > 0 && pending.can_accept_commands(), |ui| {
                    ui.spacing_mut().button_padding = egui::Vec2::splat(2.);

                    let mut response =
                        ui.add_image_button(images.get(unit.to_lowername()), [130., 130.]);

                    if ui.is_enabled() {
                        response = response.on_hover_cursor(CursorIcon::PointingHand);
                    }

                    if response.clicked() || response.secondary_clicked() {
                        set_ui_sound(ui.ctx(), None);
                    }

                    if response.clicked()
                        && pending.push(TurnCommand::BuyUnits {
                            planet_id: planet.id,
                            unit: *unit,
                            count: 1,
                        })
                    {
                        player.resources -= unit.price();
                        planet.buy.push(*unit);
                        if let Some(warning) = energy_shortage_warning(
                            next_turn_energy,
                            EnergyGrid::for_operating_unit(planet, *unit, solar_band),
                        ) {
                            message.write(warning);
                        }
                        let added = EnergyGrid::for_operating_unit(planet, *unit, solar_band);
                        next_turn_energy.supply =
                            next_turn_energy.supply.saturating_add(added.supply);
                        next_turn_energy.demand =
                            next_turn_energy.demand.saturating_add(added.demand);
                        set_ui_sound(ui.ctx(), Some(SoundEffect::purchase(*unit)));
                    }

                    if !unit.is_building()
                        && *unit != Unit::space_dock()
                        && response.secondary_clicked()
                    {
                        // Buy 5 new units (or maximum possible)
                        let n = limit.min(5);

                        if n > 0
                            && pending.push(TurnCommand::BuyUnits {
                                planet_id: planet.id,
                                unit: *unit,
                                count: n,
                            })
                        {
                            player.resources -= unit.price() * n;
                            planet.buy.extend(vec![*unit; n]);
                            set_ui_sound(ui.ctx(), Some(SoundEffect::purchase(*unit)));
                        }
                    }

                    if count > 0 {
                        let text = match unit {
                            Unit::Building(Building::MissileSilo) => Some(format!(
                                "{}/{}",
                                planet.missile_capacity(),
                                planet.max_missile_capacity()
                            )),
                            Unit::Building(Building::JumpGate) => {
                                Some(format!("{}/{}", planet.jump_gate, planet.max_jump_capacity()))
                            },
                            Unit::Building(Building::Laboratory) => {
                                Some(format!("1:{}", 1. + 0.5 * (5 - count) as f32))
                            },
                            _ => None,
                        };

                        if let Some(text) = text {
                            ui.add_text_on_image(
                                text,
                                Color32::WHITE,
                                TextStyle::Body,
                                response.rect.right_top() - egui::Vec2::new(3., -3.),
                                Align2::RIGHT_TOP,
                            );
                        }
                    }

                    let rect = ui.add_text_on_image(
                        count.to_string(),
                        Color32::WHITE,
                        TextStyle::Heading,
                        response.rect.left_bottom(),
                        Align2::LEFT_BOTTOM,
                    );

                    if bought > 0 {
                        ui.add_text_on_image(
                            format!(" (+{})", bought),
                            Color32::WHITE,
                            TextStyle::Body,
                            rect.right_bottom() - egui::Vec2::new(6., 7.),
                            Align2::LEFT_BOTTOM,
                        );
                    }

                    response
                        .on_hover_ui(|ui| {
                            draw_unit_hover(
                                ui,
                                unit,
                                count,
                                settings.brief_hover_info,
                                state,
                                player,
                                planet,
                                solar_band,
                                &mut senate,
                                senate_queues_fit,
                                pending,
                                message,
                                None,
                                images,
                            );
                        })
                        .on_disabled_hover_ui(|ui| {
                            draw_unit_hover(
                                ui,
                                unit,
                                count,
                                settings.brief_hover_info,
                                state,
                                player,
                                planet,
                                solar_band,
                                &mut senate,
                                senate_queues_fit,
                                pending,
                                message,
                                purchase.as_ref().err().map(ToString::to_string),
                                images,
                            );
                        });
                });
            }
        });
    }
}
