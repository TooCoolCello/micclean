//! Scope: the sound going in and coming out, by pitch, and what the gate makes of it.

use super::*;

impl App {
    pub fn scope_page(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.tool_header(ui, "What comes in and what goes out, by pitch");
        let p = ui::pal(ui);
        // The graph takes what the cards leave, and stays when they have to scroll.
        let id = ui.scope_id().with("cards");
        let cards = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        let height = (ui.available_height() - cards - frame::Fit::of(ui).gap() - 54.0).max(150.0);
        ui::card(ui, |ui| {
            // Bypass leaves the EQ out, and then its curve says nothing.
            let bypassed = self.saved.params.bypass || self.bypass_hold;
            let rack = self.saved.params.rack.iter().flatten().filter(|s| s.on && !bypassed);
            let eqs: Vec<_> = rack.filter_map(|s| if let Fx::Eq(t) = &s.fx { Some(t) } else { None }).collect();
            let keys = [(ui::Mark::Fill, p.accent, "Going out"), (ui::Mark::Line, p.text2, "From your mic"), (ui::Mark::Line, p.warn, "EQ")];
            ui::legend(ui, if eqs.is_empty() { &keys[..2] } else { &keys });
            spectrum(ui, m, !self.mute_output, &eqs, height);
        });
        let used = frame::scroll(ui, |ui| {
            ui::columns(ui, &["Levels", "Gate"], 280.0, |ui, i| match i {
                0 => {
                    level_row(ui, "In", m.in_db, None);
                    level_row(ui, "Out", self.out_db(m), Some(ui::GOOD));
                }
                _ => {
                    let mut why = match m.noise_match.and_then(|i| self.saved.profiles.noises.get(i)) {
                        Some(n) if m.reason == "learned noise" => format!("Noise: {}", n.name),
                        _ => m.reason.to_string(),
                    };
                    if let Some(first) = why.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    let state = match m.gate_gain_db {
                        _ if m.gate_open => "Open",
                        db if db > SHUT_DB => "Turned down",
                        _ => "Muted",
                    };
                    value_row(ui, state, &why);
                    part_row(ui, "Voice", m.vad, p.accent, &format!("{:.0}%", m.vad * 100.0));
                    value_row(ui, "Pitch", &m.pitch_hz.map_or("None".into(), |f| format!("{f:.0} Hz")));
                }
            });
            let desc = if self.saved.devices.monitor.is_some() {
                "Sends your mic without cleaning, to compare. Echo cancellation and the limiter stay on"
            } else {
                "Sends your mic without cleaning, to compare. Turn on Hear myself to hear the difference yourself"
            };
            ui::setting(ui, icon::POWER, "Bypass", desc, |ui| {
                ui::switch(ui, &mut self.saved.params.bypass, "Bypass");
            });
            ui.min_rect().height()
        });
        remember_height(ui, id, cards, used);
    }
}

/// What goes out (bars, none while `out` is off), what comes in (line) and what the EQs that are on
/// do together (a curve on its own scale of 18 dB each way).
fn spectrum(ui: &mut egui::Ui, m: &Meters, out: bool, eqs: &[&dsp::Tone], height: f32) {
    let pal = ui::pal(ui);
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let rect = all.with_max_y(all.bottom() - 20.0); // the numbers stand under the plot
    let painter = ui.painter_at(all);
    painter.rect_filled(rect, 4.0, pal.graph);
    let x_of = |f: f32| rect.left() + rect.width() * ((f / SPEC_LO).ln() / SPEC_SPAN.ln()).clamp(0.0, 1.0);
    let y_db = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
    let y_eq = |db: f32| rect.center().y - rect.height() * 0.5 * (db / 18.0).clamp(-1.0, 1.0);
    for (f, label) in [(50.0, "50 Hz"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1e3, "1k"), (2e3, "2k"), (5e3, "5k"), (1e4, "10k")] {
        let x = x_of(f);
        painter.vline(x, rect.y_range(), Stroke::new(1.0, pal.grid));
        painter.text(Pos2::new(x, rect.bottom() + 11.0), Align2::CENTER_CENTER, label, FontId::proportional(11.0), pal.text2);
    }
    if !eqs.is_empty() {
        painter.hline(rect.x_range(), y_eq(0.0), Stroke::new(1.0, pal.grid));
    }
    let w = rect.width() / SPEC_BINS as f32;
    for (i, &db) in m.spec_out.0.iter().enumerate().filter(|_| out) {
        let x = rect.left() + i as f32 * w;
        painter.rect_filled(Rect::from_x_y_ranges(x + 0.5..=x + w - 0.5, y_db(db)..=rect.bottom()), 1.0, pal.graph.lerp_to_gamma(pal.accent, 0.55));
    }
    let input = m.spec_in.0.iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + (i as f32 + 0.5) * w, y_db(db))).collect();
    painter.add(egui::Shape::line(input, Stroke::new(1.0, pal.text2)));

    let freqs: Vec<f32> = (0..=150).map(|i| SPEC_LO * SPEC_SPAN.powf(i as f32 / 150.0)).collect();
    let mut gains = vec![0.0; freqs.len()];
    for t in eqs {
        gains.iter_mut().zip(dsp::eq_curve(t, &[0.0; dsp::BANDS], &freqs)).for_each(|(g, b)| *g += b);
    }
    if !eqs.is_empty() {
        let curve = freqs.iter().zip(&gains).map(|(&f, &g)| Pos2::new(x_of(f), y_eq(g))).collect();
        painter.add(egui::Shape::line(curve, Stroke::new(2.0, pal.warn)));
    }
}
