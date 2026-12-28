//! Test mic: 10 seconds of your mic, as it was and cleaned.

use super::*;

impl App {
    pub fn test_mic(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.trace_out(m);
        self.tool_header(ui, "Record 10 seconds, then hear them as they were and cleaned");
        over_graph(ui, |ui| {
            let recording = self.record_progress.is_some() && self.calib.is_none();
            // Not while Smart setup listens: the playback would end up in its measurement.
            let has_clip = self.clip.is_some() && !recording && self.calib.is_none();
            let can_record = self.record_progress.is_none() && self.running();
            let rendering = self.rendering.is_some();
            let on = self.saved.devices.monitor.as_deref().unwrap_or("your default output");
            let desc = format!("Plays on {on}. The others don't hear it.");
            let (mut record, mut original, mut cleaned, mut stop) = (false, false, false, false);
            let progress = self.record_progress.filter(|_| recording);
            let control = |ui: &mut egui::Ui| {
                stop = ui::icon_button(ui, self.playback.is_some() || rendering, icon::STOP, "Stop").clicked();
                cleaned = ui::icon_button(ui, has_clip && !rendering, icon::PLAY, if rendering { "Cleaning" } else { "Cleaned" }).clicked();
                original = ui::icon_button(ui, has_clip, icon::PLAY, "Original").clicked();
                record = ui::accent_button(ui, can_record, "Record").clicked();
            };
            ui::group(ui, icon::RECORD, "Hear the difference", &desc, control, |ui| {
                if let Some(part) = progress {
                    pages::progress(ui, part);
                }
            });
            if record {
                self.start_recording();
            }
            if original {
                self.play(false);
            }
            if cleaned {
                self.play(true);
            }
            if stop {
                self.stop_playback();
            }
        });
        history(ui, &self.trace, ui.available_height(), Some(!self.saved.muted));
    }

    pub(super) fn start_recording(&mut self) {
        self.shared.lock().unwrap().record = Some(vec![0.0; clips::record_secs(RECORD_SECS) * dsp::SR as usize]);
    }
}
