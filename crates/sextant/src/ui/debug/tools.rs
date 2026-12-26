// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The tools of the debug page: counted frames, tests, WAV files and audio
//! devices.

use eframe::egui;

use crate::app::App;
use crate::theme;

/// Draws the tools.
pub(crate) fn show(app: &mut App, ui: &mut egui::Ui) {
    stream_section(app, ui);
    ui.separator();
    tx_tools_section(app, ui);
    ui.separator();
    audio_section(app, ui);
}

/// The frames of the last transmission, and the age of the last packet.
fn stream_section(app: &App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("stream"));
    let stats = app.last_rx_stats.map_or_else(
        || "no stream yet".to_owned(),
        |s| format!("rx {} · lost {} · late {}", s.received, s.lost, s.late),
    );
    let heard = app
        .link_last_heard_secs
        .map_or_else(String::new, |s| format!("\nlink heard {s:.0}s ago"));
    ui.label(
        egui::RichText::new(format!("{stats}{heard}"))
            .font(egui::FontId::new(11.0, egui::FontFamily::Monospace))
            .color(theme::TEXT_SECONDARY),
    );
}

/// The transmission of silence, and WAV files.
fn tx_tools_section(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("tx tools"));
    let connected = matches!(app.status, crate::session::ConnStatus::Connected { .. });
    if ui
        .add_enabled(
            connected && !app.active_tx,
            egui::Button::new("TX silence 2s"),
        )
        .clicked()
    {
        app.tx_silence_test();
    }
    ui.label(theme::section_label("wav file"));
    let _resp = ui.text_edit_singleline(&mut app.wav_path);
    ui.horizontal(|ui| {
        if ui.button("Play locally").clicked() {
            app.play_wav();
        }
        if ui
            .add_enabled(connected, egui::Button::new("Transmit"))
            .clicked()
        {
            app.transmit_wav();
        }
        if app.active_tx && ui.button("Stop transmission").clicked() {
            app.toggle_ptt();
        }
    });
    if let Some(progress) = app.audio_state.playback {
        ui.label(format!(
            "Local playback: {}s remaining of {}s",
            progress.remaining().as_secs(),
            progress.total().as_secs()
        ));
        if ui.button("Stop playback").clicked() {
            app.stop_playback();
        }
    }
    if let Some(progress) = app.audio_state.file_tx {
        ui.label(format!(
            "File transmission: {}s remaining of {}s",
            progress.remaining().as_secs(),
            progress.total().as_secs()
        ));
    }
}

/// The devices, the level of received audio, and the recording of it.
fn audio_section(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::section_label("audio"));
    device_pickers(app, ui);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(theme::section_label("rx"));
        theme::level_meter(ui, app.audio_state.rx_level, theme::OK);
    });
    ui.add_space(4.0);
    if app.audio_state.recording {
        if ui.button("■ Stop recording").clicked() {
            app.stop_recording();
        }
    } else if ui.button("● Record RX to WAV").clicked() {
        app.start_recording();
    }
}

/// The lists to choose the microphone and the speaker from, and a button that
/// looks for devices again.
pub(crate) fn device_pickers(app: &mut App, ui: &mut egui::Ui) {
    let inputs = &app.audio_state.inputs;
    let input_changed = device_combo(ui, "in", &mut app.input_device, inputs);
    let outputs = &app.audio_state.outputs;
    let output_changed = device_combo(ui, "out", &mut app.output_device, outputs);
    if input_changed || output_changed {
        app.apply_audio_devices();
    }
    if ui.small_button("Refresh device list").clicked() {
        app.refresh_devices();
    }
}

/// A list to choose a device from. An empty name is the default device of the
/// system. Returns whether another one was chosen.
fn device_combo(ui: &mut egui::Ui, label: &str, selected: &mut String, devices: &[String]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(theme::section_label(label));
        let display = if selected.is_empty() {
            "Default"
        } else {
            selected.as_str()
        };
        egui::ComboBox::from_id_salt(label)
            .selected_text(display)
            .width(200.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(selected.is_empty(), "Default")
                    .clicked()
                {
                    selected.clear();
                    changed = true;
                }
                for dev in devices {
                    if ui.selectable_label(selected == dev, dev).clicked() {
                        selected.clone_from(dev);
                        changed = true;
                    }
                }
            });
    });
    changed
}
