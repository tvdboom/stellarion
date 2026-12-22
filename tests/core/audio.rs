use super::*;

use crate::core::missions::Mission;
use crate::core::ui::utils::{toggle, CustomUi};

/// Runs actual egui pointer press/release frames against an interactive widget.
fn click_widget(
    enabled: bool,
    button: egui::PointerButton,
    override_sound: Option<Option<SoundEffect>>,
    mut widget: impl FnMut(&mut egui::Ui) -> egui::Response,
) -> Vec<SoundEffect> {
    let context = egui::Context::default();
    let mut rect = egui::Rect::NOTHING;
    let mut sounds = Vec::new();
    for pressed in [None, Some(true), Some(false)] {
        let events = pressed.map_or_else(Vec::new, |pressed| {
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        });
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..default()
            },
            |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    let response = widget(ui);
                    rect = response.rect;
                    if response.clicked() {
                        if let Some(sound) = override_sound {
                            set_ui_sound(ui.ctx(), sound);
                        }
                    }
                });
                if let Some(sound) = take_ui_sound(ui.ctx()) {
                    sounds.push(sound);
                }
            },
        );
        output.textures_delta.clear();
    }
    sounds
}

#[test]
fn button_clicks_ignore_disabled_widgets_and_secondary_clicks() {
    for enabled in [true, false] {
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            let sounds = click_widget(enabled, button, None, |ui| ui.button("Back"));
            if enabled && button == egui::PointerButton::Primary {
                assert_eq!(sounds, [SoundEffect::Button]);
            } else {
                assert!(sounds.is_empty());
            }
        }
    }
}

#[test]
fn gameplay_controls_share_click_feedback() {
    let primary = egui::PointerButton::Primary;
    let images = ImageIds::default();
    assert_eq!(
        click_widget(true, primary, None, |ui| ui.add_custom_button("Cancel mission", &images)),
        [SoundEffect::Button]
    );
    assert_eq!(
        click_widget(true, primary, None, |ui| {
            sized_image_tile_button(ui, images.get("metal"), false, egui::vec2(74.0, 50.0))
        }),
        [SoundEffect::Button]
    );
    let mut checked = false;
    assert_eq!(
        click_widget(true, primary, None, |ui| ui.add(toggle(&mut checked))),
        [SoundEffect::Button]
    );
    assert!(checked);
    assert_eq!(
        click_widget(true, primary, None, |ui| ui.selectable_label(false, "Missions")),
        [SoundEffect::Button]
    );
}

#[test]
fn backgrounds_text_fields_and_drag_controls_are_silent() {
    let primary = egui::PointerButton::Primary;
    for sense in [egui::Sense::click(), egui::Sense::hover(), egui::Sense::click_and_drag()] {
        assert!(click_widget(true, primary, None, |ui| {
            ui.allocate_exact_size(egui::vec2(120.0, 40.0), sense).1
        })
        .is_empty());
    }
    let mut value = 0.5;
    assert!(click_widget(true, primary, None, |ui| {
        ui.add(egui::Slider::new(&mut value, 0.0..=1.0))
    })
    .is_empty());
    let mut text = String::new();
    assert!(click_widget(true, primary, None, |ui| ui.text_edit_singleline(&mut text)).is_empty());
}

#[test]
fn action_feedback_replaces_the_generic_click() {
    for sound in [
        SoundEffect::ShipPurchased,
        SoundEffect::BuildingQueued,
        SoundEffect::DefensePurchased,
        SoundEffect::MissionLaunched,
    ] {
        assert_eq!(
            click_widget(true, egui::PointerButton::Primary, Some(Some(sound)), |ui| {
                ui.button("Confirm")
            }),
            [sound]
        );
    }
    assert!(click_widget(true, egui::PointerButton::Primary, Some(None), |ui| {
        ui.button("Send mission")
    })
    .is_empty());
}

#[test]
fn keyboard_button_activation_has_click_feedback() {
    let context = egui::Context::default();
    let mut sounds = Vec::new();
    for pressed in [None, Some(true), Some(false)] {
        let events = pressed.map_or_else(Vec::new, |pressed| {
            vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        });
        context
            .run_ui(
                egui::RawInput {
                    events,
                    ..default()
                },
                |ui| {
                    let response = ui.button("Continue");
                    if pressed.is_none() {
                        response.request_focus();
                    }
                    if let Some(sound) = take_ui_sound(ui.ctx()) {
                        sounds.push(sound);
                    }
                },
            )
            .drop_without_applying_deltas();
    }
    assert_eq!(sounds, [SoundEffect::Button]);
}

#[test]
fn ui_audio_plays_each_click_once_when_layout_repeats() {
    use bevy_egui::{EguiContext, EguiUserTextures, PrimaryEguiContext};

    let mut app = App::new();
    app.init_resource::<EguiUserTextures>()
        .add_message::<PlayAudioMsg>()
        .add_systems(Update, play_ui_audio);
    let mut egui_context = EguiContext::default();
    let context = egui_context.get_mut().clone();
    app.world_mut().spawn((egui_context, PrimaryEguiContext));
    let mut rect = egui::Rect::NOTHING;
    for pressed in [None, Some(true), Some(false), Some(true), Some(false)] {
        let events = pressed.map_or_else(Vec::new, |pressed| {
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        });
        context
            .run_ui(
                egui::RawInput {
                    events,
                    ..default()
                },
                |ui| {
                    // A pass without feedback must not suppress a later pass's activation.
                    app.world_mut().run_schedule(Update);
                    rect = ui.button("Back").rect;
                    app.world_mut().run_schedule(Update);
                    app.world_mut().run_schedule(Update);
                },
            )
            .drop_without_applying_deltas();
    }
    let requests =
        app.world_mut().resource_mut::<Messages<PlayAudioMsg>>().drain().collect::<Vec<_>>();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.name == "ui-click"));
}

#[test]
fn mission_launch_confirmation_is_considerably_attenuated() {
    let request = SoundEffect::MissionLaunched.request();
    assert_eq!(request.name, "launch");
    assert_eq!(request.volume, SoundEffect::MISSION_LAUNCH_VOLUME);
    assert_eq!(SoundEffect::Button.request().volume, 0.0);
    assert_eq!(SoundEffect::ShipPurchased.request().volume, 0.0);
}

#[test]
fn master_volume_preserves_the_mix_and_zero_is_silent() {
    let explosion = PlayAudioMsg::new("large explosion");
    assert_eq!(explosion.volume, -8.0);
    assert_eq!(PlayAudioMsg::new("explosion").volume, -14.0);
    assert_eq!(PlayAudioMsg::new("short explosion").volume, -18.0);
    assert_eq!(PlayAudioMsg::new("death ray").volume, -4.0);
    assert_eq!(PlayAudioMsg::new("beam fire").volume, -10.0);
    assert_eq!(PlayAudioMsg::new("bomb release").volume, -18.0);
    assert_eq!(PlayAudioMsg::new("missile miss").volume, -11.0);
    for name in ["shield impact", "laser fire", "missile fire"] {
        assert_eq!(PlayAudioMsg::new(name).volume, -14.0);
    }
    assert_eq!(PlayAudioMsg::new("beam fire").rate(0.8).playback_rate, 0.8);
    assert_eq!(PlayAudioMsg::new("beam fire").gain(-6.0).volume, -6.0);
    for name in ["horn", "repair", "victory", "draw", "defeat"] {
        assert_eq!(PlayAudioMsg::new(name).volume, -12.0);
    }
    let music = PlayAudioMsg::new("music").background();
    for level in [1.0, 0.5, 0.25] {
        let mixed = output_volume(explosion.volume, level);
        assert!((mixed - output_volume(music.volume, level) - 22.0).abs() < 0.001);
    }
    assert!((output_volume(0.0, 0.5) + 6.0206).abs() < 0.001);
    for level in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(output_volume(explosion.volume, level), -60.0);
    }
    assert_eq!(output_volume(explosion.volume, 2.0), explosion.volume);
}

#[test]
fn incomplete_settings_are_rejected() {
    let mut json = serde_json::to_value(Settings::default()).unwrap();
    json.as_object_mut().unwrap().remove("volume");
    assert!(serde_json::from_value::<Settings>(json).is_err());
}

#[test]
fn mute_toggle_restores_previous_mode_and_volume_through_playback_system() {
    for mode in [AudioState::NoMusic, AudioState::Sound] {
        let mut app = App::new();
        app.insert_resource(Settings {
            audio: mode,
            volume: 0.37,
            ..default()
        })
        .insert_resource(State::new(GameState::Playing))
        .init_resource::<NextState<AudioState>>()
        .add_message::<ChangeAudioMsg>()
        .add_message::<PlayAudioMsg>()
        .add_message::<PauseAudioMsg>()
        .add_message::<StopAudioMsg>()
        .add_message::<MuteAudioMsg>()
        .add_systems(Update, update_audio);
        for _ in 0..2 {
            app.world_mut().write_message(ChangeAudioMsg(None));
            app.update();
            let muted = app.world().resource::<Settings>();
            assert_eq!(muted.audio, AudioState::Mute);
            assert_eq!(muted.volume, 0.0);
            // Reapplying mute must not overwrite the remembered level.
            app.world_mut().write_message(ChangeAudioMsg(Some(AudioState::Mute)));
            app.update();
            app.world_mut().write_message(ChangeAudioMsg(None));
            app.update();
            let restored = app.world().resource::<Settings>();
            assert_eq!(restored.audio, mode);
            assert_eq!(restored.volume, 0.37);
        }
    }
}

#[test]
fn volume_arrow_keys_step_clamp_and_restore_audio_mode() {
    let mut app = App::new();
    app.insert_resource(Settings {
        audio: AudioState::NoMusic,
        volume: 0.37,
        ..default()
    })
    .init_resource::<ButtonInput<KeyCode>>()
    .insert_resource(State::new(GameState::Playing))
    .init_resource::<NextState<AudioState>>()
    .add_message::<ChangeAudioMsg>()
    .add_message::<VolumeFeedbackMsg>()
    .add_message::<PlayAudioMsg>()
    .add_message::<PauseAudioMsg>()
    .add_message::<StopAudioMsg>()
    .add_message::<MuteAudioMsg>()
    .add_systems(Update, (toggle_audio, update_audio).chain());
    let press = |app: &mut App, keys: &[KeyCode]| {
        let mut keyboard = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keyboard.reset_all();
        for key in keys {
            keyboard.press(*key);
        }
        app.update();
    };
    let mut feedback = app.world().resource::<Messages<VolumeFeedbackMsg>>().get_cursor();
    press(&mut app, &[KeyCode::ArrowUp]);
    assert_eq!(app.world().resource::<Settings>().volume, 0.47);
    assert_eq!(feedback.read(app.world().resource::<Messages<VolumeFeedbackMsg>>()).count(), 1);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
    app.update();
    assert_eq!(app.world().resource::<Settings>().volume, 0.47, "holding does not repeat");
    press(&mut app, &[KeyCode::ControlLeft, KeyCode::ArrowUp]);
    assert_eq!(app.world().resource::<Settings>().volume, 0.47);
    assert_eq!(feedback.read(app.world().resource::<Messages<VolumeFeedbackMsg>>()).count(), 0);
    press(&mut app, &[KeyCode::ArrowDown]);
    assert_eq!(app.world().resource::<Settings>().volume, 0.37);
    for _ in 0..12 {
        press(&mut app, &[KeyCode::ArrowUp]);
    }
    assert_eq!(app.world().resource::<Settings>().volume, 1.0);
    for _ in 0..10 {
        press(&mut app, &[KeyCode::ArrowDown]);
    }
    assert_eq!(app.world().resource::<Settings>().volume, 0.0);
    assert_eq!(app.world().resource::<Settings>().audio, AudioState::Mute);
    press(&mut app, &[KeyCode::ArrowDown]);
    assert_eq!(app.world().resource::<Settings>().volume, 0.0);
    press(&mut app, &[KeyCode::ArrowUp]);
    assert_eq!(app.world().resource::<Settings>().volume, 0.1);
    assert_eq!(app.world().resource::<Settings>().audio, AudioState::NoMusic);
}

#[test]
fn muted_preferences_remember_the_mode_and_level_after_reload() {
    let mut settings = Settings {
        audio: AudioState::Sound,
        volume: 0.62,
        ..default()
    };
    settings.set_audio_mode(AudioState::Mute);
    let mut loaded: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    loaded.set_audio_mode(loaded.restored_audio_mode());
    assert_eq!(loaded.audio, AudioState::Sound);
    assert_eq!(loaded.volume, 0.62);
}

/// Runs the real hover popup and slider against pointer input on a small viewport.
fn volume_frame(
    context: &egui::Context,
    settings: &mut Settings,
    events: Vec<egui::Event>,
) -> (egui::Rect, Option<egui::Rect>, egui::CursorIcon) {
    volume_frame_in_state(context, settings, events, false)
}

fn volume_frame_in_state(
    context: &egui::Context,
    settings: &mut Settings,
    events: Vec<egui::Event>,
    in_combat: bool,
) -> (egui::Rect, Option<egui::Rect>, egui::CursorIcon) {
    volume_frame_with_scroll(context, settings, events, in_combat, true)
}

fn volume_frame_with_scroll(
    context: &egui::Context,
    settings: &mut Settings,
    events: Vec<egui::Event>,
    in_combat: bool,
    allow_scroll: bool,
) -> (egui::Rect, Option<egui::Rect>, egui::CursorIcon) {
    let mut button_rect = egui::Rect::NOTHING;
    let mut slider_rect = None;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..default()
        },
        |ui| {
            let context = ui.ctx();
            scroll_volume(context, settings, in_combat && allow_scroll);
            egui::Area::new(egui::Id::new("test audio"))
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-8.0, 8.0))
                .show(context, |ui| {
                    let button = audio_mode_button(ui, settings.audio);
                    button_rect = button.rect;
                    slider_rect =
                        volume_popover(&button, settings, false, allow_scroll).map(|response| {
                            context.data_mut(|data| {
                                data.insert_temp(egui::Id::new("test volume slider"), response.id);
                            });
                            response.rect
                        });
                });
        },
    );
    output.textures_delta.clear();
    (button_rect, slider_rect, output.platform_output.cursor_icon)
}

#[test]
fn hover_volume_popup_allows_dragging_and_closes_after_leaving() {
    let context = egui::Context::default();
    let mut settings = Settings {
        audio: AudioState::Sound,
        volume: 0.73,
        ..default()
    };
    settings.set_audio_mode(AudioState::Mute);
    for _ in 0..3 {
        volume_frame(&context, &mut settings, vec![]);
    }
    let (button, _, _) = volume_frame(&context, &mut settings, vec![]);
    let hover = vec![egui::Event::PointerMoved(button.center())];
    volume_frame(&context, &mut settings, hover.clone());
    let (_, slider, _) = volume_frame(&context, &mut settings, hover);
    let slider = slider.expect("hover opens the volume popup");
    assert!(slider.left() >= 0.0 && slider.right() <= 320.0);
    assert!(slider.top() >= 0.0 && slider.bottom() <= 240.0);

    let middle = slider.center();
    let (_, _, cursor) =
        volume_frame(&context, &mut settings, vec![egui::Event::PointerMoved(middle)]);
    assert_eq!(cursor, egui::CursorIcon::PointingHand);
    let (_, shown, _) = volume_frame(
        &context,
        &mut settings,
        vec![egui::Event::PointerButton {
            pos: middle,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(shown.is_some());
    assert!((settings.volume - 0.5).abs() < 0.1);
    assert_eq!(settings.audio, AudioState::Sound, "dragging restores the pre-mute mode");
    let outside = egui::pos2(0.0, 220.0);
    let (_, shown, cursor) =
        volume_frame(&context, &mut settings, vec![egui::Event::PointerMoved(outside)]);
    assert!(shown.is_some(), "dragging beyond the popup keeps it open");
    assert_eq!(cursor, egui::CursorIcon::PointingHand);
    assert_eq!(settings.volume, 0.0);
    assert_eq!(settings.audio, AudioState::Mute);
    // Continuing the same drag above zero restores sound at the new level.
    volume_frame(&context, &mut settings, vec![egui::Event::PointerMoved(middle)]);
    assert_eq!(settings.audio, AudioState::Sound);
    assert!((settings.volume - 0.5).abs() < 0.1);
    volume_frame(&context, &mut settings, vec![egui::Event::PointerMoved(outside)]);
    volume_frame(
        &context,
        &mut settings,
        vec![egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(volume_frame(&context, &mut settings, vec![]).1.is_none());
}

#[test]
fn hovered_volume_slider_scrolls_in_ten_percent_steps_even_during_combat() {
    for in_combat in [false, true] {
        for unit in [egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point] {
            let context = egui::Context::default();
            let mut settings = Settings {
                audio: AudioState::NoMusic,
                volume: 0.4,
                ..default()
            };
            let frame = |settings: &mut Settings, events| {
                volume_frame_in_state(&context, settings, events, in_combat)
            };
            for _ in 0..3 {
                frame(&mut settings, vec![]);
            }
            let (button, _, _) = frame(&mut settings, vec![]);
            for _ in 0..2 {
                frame(&mut settings, vec![egui::Event::PointerMoved(button.center())]);
            }
            let (_, slider, _) = frame(&mut settings, vec![]);
            let middle = slider.expect("hover opens slider").center();
            frame(&mut settings, vec![egui::Event::PointerMoved(middle)]);
            let wheel = |amount| egui::Event::MouseWheel {
                unit,
                delta: egui::vec2(0.0, amount),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            };
            // OS scroll distance does not change the ten-percentage-point step.
            frame(&mut settings, vec![wheel(20.0)]);
            assert_eq!(settings.volume, 0.5);
            frame(&mut settings, vec![]);
            assert_eq!(settings.volume, 0.5, "no repeated adjustment on the next frame");
            for _ in 0..5 {
                frame(&mut settings, vec![wheel(-20.0)]);
            }
            assert_eq!(settings.volume, 0.0);
            assert_eq!(settings.audio, AudioState::Mute);
            frame(&mut settings, vec![wheel(-1.0)]);
            assert_eq!(settings.volume, 0.0);
            frame(&mut settings, vec![wheel(1.0)]);
            assert_eq!(settings.volume, 0.1);
            assert_eq!(settings.audio, AudioState::NoMusic);
            for _ in 0..12 {
                frame(&mut settings, vec![wheel(1.0)]);
            }
            assert_eq!(settings.volume, 1.0);
            if !in_combat {
                frame(&mut settings, vec![egui::Event::PointerMoved(egui::pos2(0.0, 220.0))]);
                frame(&mut settings, vec![wheel(-1.0)]);
                assert_eq!(settings.volume, 1.0, "scrolling away from the slider is ignored");
            }
        }
    }
}

#[test]
fn cinematic_volume_popup_ignores_wheel_but_keeps_pointer_and_keyboard_input() {
    let context = egui::Context::default();
    let mut settings = Settings {
        audio: AudioState::Sound,
        volume: 0.4,
        ..default()
    };
    let frame = |settings: &mut Settings, events| {
        volume_frame_with_scroll(&context, settings, events, true, false)
    };
    for _ in 0..3 {
        frame(&mut settings, vec![]);
    }
    let (button, _, _) = frame(&mut settings, vec![]);
    for _ in 0..3 {
        frame(&mut settings, vec![egui::Event::PointerMoved(button.center())]);
    }
    let slider = frame(&mut settings, vec![]).1.unwrap();
    for amount in [1.0, -1.0] {
        frame(
            &mut settings,
            vec![
                egui::Event::PointerMoved(slider.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, amount),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(settings.volume, 0.4, "cinematic wheel input must not change gain");
    }
    for pressed in [true, false] {
        frame(
            &mut settings,
            vec![egui::Event::PointerButton {
                pos: slider.center(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!((settings.volume - 0.5).abs() < 0.1, "the popup slider must remain interactive");
    let clicked_volume = settings.volume;
    // Pointer interaction with egui's drag-only slider does not assign keyboard focus.
    // Focus the actual response before checking its independent keyboard controls.
    let slider_id = context
        .data(|data| data.get_temp::<egui::Id>(egui::Id::new("test volume slider")))
        .unwrap();
    context.memory_mut(|memory| memory.request_focus(slider_id));
    frame(
        &mut settings,
        vec![egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(settings.volume > clicked_volume, "focused slider keys must still change gain");
}

#[test]
fn combat_wheel_changes_volume_once_and_popup_fades_after_scrolling() {
    let context = egui::Context::default();
    let mut settings = Settings {
        audio: AudioState::Sound,
        volume: 0.4,
        ..default()
    };
    let wheel = |amount| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, amount),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |time, events, in_combat, settings: &mut Settings| {
        let mut popup = false;
        let mut opacity = 0.0;
        let mut output = context.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                events,
                ..default()
            },
            |ui| {
                scroll_volume(ui.ctx(), settings, in_combat);
                // egui can repeat a layout pass in the same frame.
                scroll_volume(ui.ctx(), settings, in_combat);
                opacity = scroll_volume_opacity(ui.ctx());
                let button = audio_mode_button(ui, settings.audio);
                popup = volume_popover(&button, settings, false, true).is_some();
            },
        );
        output.textures_delta.clear();
        (popup, opacity)
    };
    frame(0.0, vec![wheel(1.0)], false, &mut settings);
    assert_eq!(settings.volume, 0.4, "map/menu scrolling does not adjust volume");
    assert_eq!(frame(0.1, vec![wheel(1.0)], true, &mut settings), (true, 1.0));
    assert!((settings.volume - 0.5).abs() < 0.001);
    frame(0.2, vec![wheel(-1.0); 10], true, &mut settings);
    assert_eq!(settings.audio, AudioState::Mute);
    assert_eq!(settings.volume, 0.0);
    frame(0.3, vec![wheel(1.0)], true, &mut settings);
    assert_eq!(settings.audio, AudioState::Sound);
    assert!((settings.volume - 0.1).abs() < 0.001);
    assert_eq!(frame(0.8, vec![], true, &mut settings), (true, 1.0));
    let (shown, opacity) = frame(1.4, vec![], true, &mut settings);
    assert!(shown);
    assert!((opacity - 0.5).abs() < 0.01);
    assert_eq!(frame(1.7, vec![], true, &mut settings), (false, 0.0));
    frame(1.8, vec![wheel(1.0); 12], true, &mut settings);
    assert_eq!(settings.volume, 1.0);
    assert_eq!(frame(1.9, vec![], false, &mut settings), (false, 0.0));
}

#[test]
fn keyboard_volume_feedback_uses_the_same_hold_and_fade_as_scrolling() {
    let context = egui::Context::default();
    let frame = |time, trigger| {
        let mut opacity = 0.0;
        let mut output = context.run_ui(
            egui::RawInput {
                time: Some(time),
                ..default()
            },
            |ui| {
                if trigger {
                    show_volume_feedback(ui.ctx());
                }
                opacity = scroll_volume_opacity(ui.ctx());
            },
        );
        output.textures_delta.clear();
        opacity
    };
    assert_eq!(frame(2.0, true), 1.0);
    assert_eq!(frame(2.8, false), 1.0);
    assert!((frame(3.1, false) - 0.5).abs() < 0.01);
    assert_eq!(frame(3.4, false), 0.0);
}

#[test]
fn audio_control_has_equal_top_and_right_insets_at_each_display_scale() {
    for scale in [1.0, 1.25, 2.0] {
        for size in [
            egui::vec2(400.0, 400.0),
            egui::vec2(1280.0, 720.0),
            egui::vec2(1600.0, 900.0),
            egui::vec2(1920.0, 1080.0),
        ] {
            let context = egui::Context::default();
            context.set_pixels_per_point(scale);
            let ui_scale = viewport_ui_scale(size);
            let mut settings = Settings::default();
            for mode in [AudioState::Mute, AudioState::NoMusic, AudioState::Sound] {
                settings.audio = mode;
                let mut button = egui::Rect::NOTHING;
                for _ in 0..4 {
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                            ..default()
                        },
                        |ui| {
                            button =
                                audio_controls(ui.ctx(), &mut settings, false, false, false, None)
                                    .0
                                    .rect
                        },
                    );
                    output.textures_delta.clear();
                }
                assert!(
                    (button.top() - 20.0 * ui_scale).abs() <= 2.0,
                    "viewport {size:?}, pixel scale {scale}, button {button:?}, ui scale {ui_scale}"
                );
                assert!((size.x - button.right() - 20.0 * ui_scale).abs() <= 2.0);
                assert!((button.width() - 32.0 * ui_scale).abs() <= 1.0);
                assert!((button.height() - 32.0 * ui_scale).abs() <= 1.0);
            }
        }
    }
}

#[test]
fn map_settings_gear_opens_and_closes_directly_beside_audio() {
    assert_eq!(game_settings_destination(GameState::Playing), Some(GameState::Settings));
    assert_eq!(game_settings_destination(GameState::GameMenu), Some(GameState::Settings));
    assert_eq!(game_settings_destination(GameState::Settings), Some(GameState::Playing));
    for state in [GameState::CombatMenu, GameState::Combat, GameState::EndGame] {
        assert_eq!(game_settings_destination(state), None);
    }

    let context = egui::Context::default();
    let mut settings = Settings::default();
    let mut audio = egui::Rect::NOTHING;
    let mut gear = None;
    let mut clicked = false;
    let frame = |events: Vec<egui::Event>,
                 show_gear: bool,
                 settings: &mut Settings,
                 audio: &mut egui::Rect,
                 gear: &mut Option<egui::Rect>,
                 clicked: &mut bool| {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 260.0),
                )),
                events,
                ..default()
            },
            |ui| {
                let (audio_button, settings_button) =
                    audio_controls(ui.ctx(), settings, false, show_gear, false, None);
                *audio = audio_button.rect;
                *gear = settings_button.as_ref().map(|button| button.rect);
                *clicked = settings_button.is_some_and(|button| button.clicked());
            },
        );
        output.textures_delta.clear();
    };

    for _ in 0..3 {
        frame(vec![], true, &mut settings, &mut audio, &mut gear, &mut clicked);
    }
    let gear_rect = gear.expect("map settings gear");
    assert!(gear_rect.right() < audio.left());
    assert_eq!(gear_rect.size(), audio.size());
    let center = gear_rect.center();
    frame(
        vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        true,
        &mut settings,
        &mut audio,
        &mut gear,
        &mut clicked,
    );
    frame(
        vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        true,
        &mut settings,
        &mut audio,
        &mut gear,
        &mut clicked,
    );
    assert!(clicked);
    let state = game_settings_destination(GameState::Playing).unwrap();
    assert_eq!(state, GameState::Settings);

    frame(
        vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        true,
        &mut settings,
        &mut audio,
        &mut gear,
        &mut clicked,
    );
    frame(
        vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        true,
        &mut settings,
        &mut audio,
        &mut gear,
        &mut clicked,
    );
    assert!(clicked);
    assert_eq!(game_settings_destination(state), Some(GameState::Playing));

    frame(vec![], false, &mut settings, &mut audio, &mut gear, &mut clicked);
    assert!(gear.is_none());
}

#[test]
fn combat_settings_hover_panel_stays_on_screen_and_defaults_to_sequential_fire() {
    let context = egui::Context::default();
    let mut settings = Settings::default();
    let mut button = egui::Rect::NOTHING;
    let mut panel = None;
    let frame = |events: Vec<egui::Event>,
                 settings: &mut Settings,
                 button: &mut egui::Rect,
                 panel: &mut Option<egui::Rect>| {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 260.0),
                )),
                events,
                ..default()
            },
            |ui| {
                egui::Area::new(egui::Id::new("test combat settings"))
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-60.0, 20.0))
                    .show(ui.ctx(), |ui| {
                        let response = settings_gear_button(ui, "Combat settings");
                        *button = response.rect;
                        *panel = combat_settings_popover(&response, settings, false, false);
                    });
            },
        );
        output.textures_delta.clear();
    };

    for _ in 0..3 {
        frame(vec![], &mut settings, &mut button, &mut panel);
    }
    frame(vec![egui::Event::PointerMoved(button.center())], &mut settings, &mut button, &mut panel);
    frame(vec![egui::Event::PointerMoved(button.center())], &mut settings, &mut button, &mut panel);

    let panel = panel.expect("hovering the gear opens combat settings");
    assert!(panel.left() >= 0.0 && panel.right() <= 360.0);
    assert!(panel.top() >= 0.0 && panel.bottom() <= 260.0);
    assert_eq!(combat_speed_step(settings.combat_speed), 0);
    assert!(!settings.combat_volley_fire);
    assert!(!settings.combat_individual_units);
}

#[test]
fn battle_chooser_gear_selects_image_modes_and_yields_to_volume() {
    fn image_tile(
        shapes: &[egui::epaint::ClippedShape],
        texture: egui::TextureId,
    ) -> Option<(egui::Rect, egui::Color32)> {
        shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id == texture => {
                Some((mesh.calc_bounds(), mesh.vertices.first()?.color))
            },
            _ => None,
        })
    }

    for size in [egui::vec2(280.0, 240.0), egui::vec2(1280.0, 720.0)] {
        let context = egui::Context::default();
        let mut style = (*context.global_style()).clone();
        style.animation_time = 0.0;
        context.set_global_style(style);
        let images = ImageIds(HashMap::from([
            ("combat schematic".into(), egui::TextureId::User(71)),
            ("combat cinematic".into(), egui::TextureId::User(72)),
        ]));
        let mut state = UiState::default();
        let mut settings = Settings::default();
        let frame = |events, _state: &mut UiState, settings: &mut Settings| {
            let mut controls = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..default()
                },
                |ui| {
                    controls = Some(audio_controls(
                        ui.ctx(),
                        settings,
                        false,
                        false,
                        false,
                        Some(&images),
                    ));
                },
            );
            output.textures_delta.clear();
            let (audio, gear) = controls.unwrap();
            (output, audio.rect, gear.unwrap().rect)
        };
        for _ in 0..3 {
            frame(Vec::new(), &mut state, &mut settings);
        }
        let (output, audio, gear) = frame(Vec::new(), &mut state, &mut settings);
        assert!(gear.right() < audio.left());
        assert_eq!(gear.size(), audio.size());
        assert!(image_tile(&output.shapes, egui::TextureId::User(71)).is_none());
        for _ in 0..2 {
            frame(vec![egui::Event::PointerMoved(gear.center())], &mut state, &mut settings);
        }
        let (output, _, _) = frame(Vec::new(), &mut state, &mut settings);
        let schematic = image_tile(&output.shapes, egui::TextureId::User(71)).unwrap();
        let cinematic = image_tile(&output.shapes, egui::TextureId::User(72)).unwrap();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        assert!(viewport.contains_rect(schematic.0));
        assert!(viewport.contains_rect(cinematic.0));
        assert!((schematic.0.top() - cinematic.0.top()).abs() < 0.1);
        assert_eq!(schematic.1, egui::Color32::WHITE);
        assert_ne!(cinematic.1, egui::Color32::WHITE);

        for (target, expected) in
            [(cinematic.0, CombatView::Cinematic), (schematic.0, CombatView::Schematic)]
        {
            for pressed in [true, false] {
                frame(
                    vec![
                        egui::Event::PointerMoved(target.center()),
                        egui::Event::PointerButton {
                            pos: target.center(),
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    &mut state,
                    &mut settings,
                );
            }
            assert_eq!(settings.combat_view, expected);
            assert!(state.in_combat.is_none(), "choosing a view must not begin combat");
        }
        let (output, _, _) =
            frame(vec![egui::Event::PointerMoved(audio.center())], &mut state, &mut settings);
        assert!(image_tile(&output.shapes, egui::TextureId::User(71)).is_none());
        assert!(image_tile(&output.shapes, egui::TextureId::User(72)).is_none());
        assert_eq!(settings.combat_view, CombatView::Schematic);
        assert_eq!(settings.combat_speed, 1.0);
    }
}

#[test]
fn combat_and_volume_hover_panels_are_mutually_exclusive() {
    let context = egui::Context::default();
    let mut settings = Settings::default();
    let mut combat_button = egui::Rect::NOTHING;
    let mut volume_button = egui::Rect::NOTHING;
    let mut combat_panel = None;
    let mut volume_panel = None;
    let frame = |events: Vec<egui::Event>,
                 settings: &mut Settings,
                 combat_button: &mut egui::Rect,
                 volume_button: &mut egui::Rect,
                 combat_panel: &mut Option<egui::Rect>,
                 volume_panel: &mut Option<egui::Rect>| {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 260.0),
                )),
                events,
                ..default()
            },
            |ui| {
                egui::Area::new(egui::Id::new("test adjacent combat controls"))
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-20.0, 20.0))
                    .show(ui.ctx(), |ui| {
                        ui.horizontal(|ui| {
                            let combat = settings_gear_button(ui, "Combat settings");
                            let volume = audio_mode_button(ui, settings.audio);
                            *combat_button = combat.rect;
                            *volume_button = volume.rect;
                            let prefer_combat = combat.hovered();
                            let prefer_volume = volume.hovered();
                            *combat_panel =
                                combat_settings_popover(&combat, settings, prefer_volume, false);
                            *volume_panel = volume_popover(&volume, settings, prefer_combat, true)
                                .map(|response| response.rect);
                        });
                    });
            },
        );
        output.textures_delta.clear();
    };

    for _ in 0..3 {
        frame(
            vec![],
            &mut settings,
            &mut combat_button,
            &mut volume_button,
            &mut combat_panel,
            &mut volume_panel,
        );
    }
    for target in [volume_button.center(), volume_button.center(), combat_button.center()] {
        frame(
            vec![egui::Event::PointerMoved(target)],
            &mut settings,
            &mut combat_button,
            &mut volume_button,
            &mut combat_panel,
            &mut volume_panel,
        );
    }
    assert!(combat_panel.is_some());
    assert!(volume_panel.is_none(), "entering the gear must close the volume panel");

    frame(
        vec![egui::Event::PointerMoved(volume_button.center())],
        &mut settings,
        &mut combat_button,
        &mut volume_button,
        &mut combat_panel,
        &mut volume_panel,
    );
    assert!(combat_panel.is_none(), "entering volume must close combat settings");
    assert!(volume_panel.is_some());
}

#[test]
fn celestial_ambience_requires_both_close_zoom_and_proximity() {
    let landmark = Vec2::new(1_000.0, 500.0);
    assert_eq!(celestial_ambience_volume(landmark, STAR_AMBIENCE_FULL_ZOOM, landmark), -16.0);
    assert_eq!(celestial_ambience_volume(landmark, STAR_AMBIENCE_SILENT_ZOOM, landmark), -60.0);
    assert_eq!(
        celestial_ambience_volume(
            landmark + Vec2::new(STAR_AMBIENCE_FAR_DISTANCE, 0.0),
            STAR_AMBIENCE_FULL_ZOOM,
            landmark,
        ),
        -60.0
    );

    let audible = celestial_ambience_volume(
        landmark + Vec2::new(STAR_AMBIENCE_NEAR_DISTANCE * 2.0, 0.0),
        0.72,
        landmark,
    );
    assert!((PROXIMITY_AMBIENCE_SILENCE..STAR_AMBIENCE_MAX_VOLUME).contains(&audible));
}

#[test]
fn terraforming_ambience_attenuates_with_zoom_distance_and_reveal_fade() {
    let planet = Vec2::new(1_000.0, 500.0);
    let close = terraforming_ambience_volume(planet, MIN_ZOOM, planet, 1.0);
    let middle = terraforming_ambience_volume(planet, (MIN_ZOOM + MAX_ZOOM) * 0.5, planet, 1.0);
    let far = terraforming_ambience_volume(planet, MAX_ZOOM, planet, 1.0);
    assert_eq!(close, TERRAFORMING_CLOSE_VOLUME);
    assert_eq!(far, TERRAFORMING_FAR_VOLUME);
    assert!(close > middle && middle > far && far > PROXIMITY_AMBIENCE_SILENCE);

    let offset =
        Vec2::X * (TERRAFORMING_NEAR_DISTANCE + TERRAFORMING_FAR_DISTANCE) * 0.5 * MIN_ZOOM;
    let distant = terraforming_ambience_volume(planet + offset, MIN_ZOOM, planet, 1.0);
    assert!((PROXIMITY_AMBIENCE_SILENCE..close).contains(&distant));
    assert_eq!(
        terraforming_ambience_volume(
            planet + Vec2::X * TERRAFORMING_FAR_DISTANCE * MAX_ZOOM,
            MAX_ZOOM,
            planet,
            1.0
        ),
        PROXIMITY_AMBIENCE_SILENCE
    );
    assert!(terraforming_ambience_volume(planet, MIN_ZOOM, planet, 0.25) < close);
    assert_eq!(
        terraforming_ambience_volume(planet, MIN_ZOOM, planet, 0.0),
        PROXIMITY_AMBIENCE_SILENCE
    );
}

#[test]
fn mission_hover_gets_stronger_as_the_map_zooms_in() {
    let close = mission_hover_volume(MIN_ZOOM);
    let middle = mission_hover_volume((MIN_ZOOM + MAX_ZOOM) * 0.5);
    let far = mission_hover_volume(MAX_ZOOM);

    assert_eq!(close, MISSION_HOVER_CLOSE_VOLUME);
    assert_eq!(far, MISSION_HOVER_FAR_VOLUME);
    assert!(close > middle && middle > far);
    assert_eq!(mission_hover_volume(MIN_ZOOM - 1.0), close);
    assert_eq!(mission_hover_volume(MAX_ZOOM + 1.0), far);
}

/// Builds the real playback system without opening a speaker or GPU device.
fn audio_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_resource::<Assets<AudioInstance>>()
        .init_resource::<Audio>()
        .init_resource::<WorldAssets>()
        .init_resource::<PlayingAudio>()
        .init_resource::<Settings>()
        .add_message::<PlayAudioMsg>()
        .add_systems(Update, play_audio);
    app
}

#[test]
fn repeated_clicks_are_queued_even_after_the_previous_instance_is_gone() {
    let mut app = audio_app();
    for _ in 0..2 {
        app.world_mut().write_message(SoundEffect::Button.request());
    }
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0["ui-click"].len(), 2);

    // Discard the device queue to model completed instances: neither the
    // channel nor the asset store knows about the previous handles anymore.
    app.insert_resource(Audio::default());
    app.world_mut().write_message(SoundEffect::Button.request());
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0["ui-click"].len(), 1);
}

#[test]
fn combat_sound_bursts_are_capped_across_frames_and_release_finished_slots() {
    let mut app = audio_app();
    let effects = [
        "explosion",
        "short explosion",
        "large explosion",
        "death ray",
        "repair",
        "shield impact",
        "laser fire",
        "beam fire",
        "missile fire",
        "missile miss",
    ];
    for _ in 0..3 {
        for name in effects {
            for _ in 0..100 {
                app.world_mut().write_message(PlayAudioMsg::new(name));
            }
        }
        app.update();
        for name in effects {
            assert_eq!(app.world().resource::<PlayingAudio>().0[name].len(), 10);
        }
    }

    // An unrelated cue still plays when all combat effects are at capacity.
    app.world_mut().resource_mut::<Settings>().audio = AudioState::Sound;
    app.world_mut().write_message(SoundEffect::Button.request());
    app.world_mut().write_message(PlayAudioMsg::new("music").background());
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0["ui-click"].len(), 1);
    assert_eq!(app.world().resource::<PlayingAudio>().0["music"].len(), 1);

    // Model Kira having consumed the queue and removed completed instances.
    app.insert_resource(Audio::default());
    for name in effects {
        for _ in 0..3 {
            app.world_mut().write_message(PlayAudioMsg::new(name));
        }
    }
    app.update();
    for name in effects {
        assert_eq!(app.world().resource::<PlayingAudio>().0[name].len(), 3);
    }
}

#[test]
fn mute_discards_requests_and_effects_mode_keeps_music_off() {
    let mut app = audio_app();
    app.world_mut().resource_mut::<Settings>().audio = AudioState::Mute;
    app.world_mut().write_message(SoundEffect::Button.request());
    app.update();
    assert!(app.world().resource::<PlayingAudio>().0.is_empty());

    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    app.world_mut().write_message(PlayAudioMsg::new("music").background());
    app.update();
    assert!(app.world().resource::<PlayingAudio>().0.is_empty());

    app.world_mut().write_message(SoundEffect::Button.request());
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0.len(), 1);

    app.world_mut().resource_mut::<Settings>().audio = AudioState::Sound;
    for _ in 0..2 {
        app.world_mut().write_message(PlayAudioMsg::new("music").background());
    }
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0["music"].len(), 1);
}

#[test]
fn looping_effects_play_once_in_effects_mode_and_stop_on_request() {
    let mut app = audio_app();
    app.add_message::<StopAudioMsg>().add_systems(Update, stop_audio.before(play_audio));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    for _ in 0..2 {
        app.world_mut().write_message(PlayAudioMsg::new("booster").looped());
    }
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0["booster"].len(), 1);
    app.world_mut().write_message(StopAudioMsg::new("booster"));
    app.update();
    assert!(!app.world().resource::<PlayingAudio>().0.contains_key("booster"));
}

#[test]
fn terraforming_ambience_shares_one_loop_and_stops_outside_play_or_when_muted() {
    let mut app = audio_app();
    app.insert_resource(State::new(AppState::Game))
        .insert_resource(State::new(GameState::Playing))
        .add_message::<StopAudioMsg>()
        .add_systems(Update, (update_terraforming_audio, stop_audio).chain().before(play_audio));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    app.world_mut().spawn((
        MainCamera,
        Transform::default(),
        Projection::Orthographic(OrthographicProjection {
            scale: MIN_ZOOM,
            ..OrthographicProjection::default_2d()
        }),
    ));
    app.update();
    assert!(!app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));

    let first = app
        .world_mut()
        .spawn((
            Transform::default(),
            TerraformingSoundSource {
                strength: 1.0,
            },
        ))
        .id();
    let second = app
        .world_mut()
        .spawn((
            Transform::from_xyz(50.0, 0.0, 0.0),
            TerraformingSoundSource {
                strength: 1.0,
            },
        ))
        .id();
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0[TERRAFORMING_AMBIENCE_NAME].len(), 1);
    app.world_mut().despawn(first);
    app.update();
    assert_eq!(app.world().resource::<PlayingAudio>().0[TERRAFORMING_AMBIENCE_NAME].len(), 1);

    app.world_mut().resource_mut::<Settings>().audio = AudioState::Mute;
    app.update();
    assert!(!app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    app.update();
    assert!(app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));

    app.insert_resource(State::new(AppState::MainMenu));
    app.update();
    assert!(!app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));
    app.insert_resource(State::new(AppState::Game));
    app.update();
    assert!(app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));
    app.world_mut().despawn(second);
    app.update();
    assert!(!app.world().resource::<PlayingAudio>().0.contains_key(TERRAFORMING_AMBIENCE_NAME));
}

/// Exercises hover lifecycle transitions without opening an audio device or window.
fn hover_audio_app() -> (App, Entity) {
    let mut app = App::new();
    app.insert_resource(State::new(AppState::Game))
        .insert_resource(State::new(GameState::Playing))
        .init_resource::<Settings>()
        .insert_resource(UiState {
            mission_hover: Some(1),
            ..default()
        })
        .insert_resource(Missions(vec![
            Mission {
                id: 1,
                ..default()
            },
            Mission {
                id: 2,
                ..default()
            },
        ]))
        .add_message::<PlayAudioMsg>()
        .add_message::<StopAudioMsg>()
        .init_resource::<PlayingAudio>()
        .init_resource::<Assets<AudioInstance>>()
        .add_systems(Update, update_mission_hover_audio);
    let mut window = Window {
        focused: true,
        ..default()
    };
    window.set_cursor_position(Some(Vec2::splat(50.)));
    let window = app.world_mut().spawn((window, PrimaryWindow)).id();
    app.world_mut().spawn((
        MainCamera,
        Projection::Orthographic(OrthographicProjection {
            scale: 1.0,
            ..OrthographicProjection::default_2d()
        }),
    ));
    (app, window)
}

fn hover_audio_frame(app: &mut App) -> (usize, usize) {
    app.update();
    let plays: Vec<_> = app.world_mut().resource_mut::<Messages<PlayAudioMsg>>().drain().collect();
    for play in &plays {
        assert_eq!(play.name, "booster");
        assert!(play.is_looped);
        assert!(!play.is_background);
        assert_eq!(play.volume, mission_hover_volume(1.0));
    }
    let stops: Vec<_> = app.world_mut().resource_mut::<Messages<StopAudioMsg>>().drain().collect();
    assert!(stops.iter().all(|stop| stop.name == "booster"));
    (plays.len(), stops.len())
}

#[test]
fn mission_hover_loops_without_restarting_until_hover_ends() {
    let (mut app, _) = hover_audio_app();
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    for hovered in [Some(1), Some(2), Some(1)] {
        app.world_mut().resource_mut::<UiState>().mission_hover = hovered;
        assert_eq!(hover_audio_frame(&mut app), (0, 0));
    }
    app.world_mut().resource_mut::<UiState>().mission_hover = None;
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
    app.world_mut().resource_mut::<UiState>().mission_hover = Some(1);
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
}

#[test]
fn mission_panel_arrow_hover_does_not_play_booster_audio() {
    let (mut app, _) = hover_audio_app();
    app.world_mut().resource_mut::<UiState>().mission_hover_from_ui = true;
    assert_eq!(hover_audio_frame(&mut app), (0, 0));

    app.world_mut().resource_mut::<UiState>().mission_hover_from_ui = false;
    assert_eq!(hover_audio_frame(&mut app), (1, 0));

    app.world_mut().resource_mut::<UiState>().mission_hover_from_ui = true;
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
}

#[test]
fn mission_hover_stops_on_mute_and_resumes_in_effects_mode() {
    let (mut app, _) = hover_audio_app();
    app.world_mut().resource_mut::<Settings>().audio = AudioState::Mute;
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::Sound;
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::Mute;
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
    app.world_mut().resource_mut::<Settings>().audio = AudioState::NoMusic;
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
}

#[test]
fn mission_hover_stops_when_the_mission_or_gameplay_disappears() {
    for next_state in [
        GameState::GameMenu,
        GameState::Settings,
        GameState::CombatMenu,
        GameState::Combat,
        GameState::EndGame,
    ] {
        let (mut app, _) = hover_audio_app();
        assert_eq!(hover_audio_frame(&mut app), (1, 0));
        app.insert_resource(State::new(next_state));
        assert_eq!(hover_audio_frame(&mut app), (0, 1));
        assert_eq!(hover_audio_frame(&mut app), (0, 0));
    }

    let (mut app, _) = hover_audio_app();
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    app.world_mut().resource_mut::<Missions>().0.clear();
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    assert_eq!(hover_audio_frame(&mut app), (0, 0));

    let (mut app, _) = hover_audio_app();
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    app.insert_resource(State::new(AppState::MainMenu));
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    app.world_mut().remove_resource::<UiState>();
    app.world_mut().remove_resource::<Missions>();
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
}

#[test]
fn mission_hover_stops_when_the_window_loses_focus_or_the_pointer() {
    let (mut app, window) = hover_audio_app();
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
    assert_eq!(hover_audio_frame(&mut app), (1, 0));
    app.world_mut().get_mut::<Window>(window).unwrap().set_cursor_position(None);
    assert_eq!(hover_audio_frame(&mut app), (0, 1));
    assert_eq!(hover_audio_frame(&mut app), (0, 0));
}
