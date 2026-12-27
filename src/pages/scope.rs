//! Scope: the sound going in and coming out, by pitch, and what the gate makes of it.

use super::*;

impl App {
    pub fn scope_page(&mut self, ui: &mut egui::Ui, m: &Meters) {
        self.tool_header(ui, "What comes in and what goes out, by pitch");
        let p = ui::pal(ui);
        frame::scroll(ui, |ui| {
            ui::card(ui, |ui| {
                ui::legend(ui, &[(ui::Mark::Fill, p.accent, "Going out"), (ui::Mark::Line, p.text2, "From your mic"), (ui::Mark::Line, p.warn, "EQ")]);
                spectrum(ui, m, &self.saved.params);
            });
            ui::columns(ui, &["Levels", "Gate"], 280.0, |ui, i| match i {
                0 => {
                    level_row(ui, "In", m.in_db, None);
                    level_row(ui, "Out", m.out_db, Some(ui::GOOD));
                }
                _ => {
                    let why = match m.noise_match.and_then(|i| self.saved.profiles.noises.get(i)) {
                        Some(n) if m.reason == "learned noise" => format!("noise: {}", n.name),
                        _ => m.reason.to_string(),
                    };
                    let state = match m.gate_gain_db {
                        _ if m.gate_open => "Open",
                        db if db > SHUT_DB => "Turned down",
                        _ => "Muted",
                    };
                    ui::row(ui, state, |ui| {
                        ui::caption_line(ui, why);
                    });
                    part_row(ui, "Voice", m.vad, p.accent, &format!("{:.0}%", m.vad * 100.0));
                    ui::row(ui, "Pitch", |ui| {
                        ui::reading(ui, 60.0, m.pitch_hz.map_or("None".into(), |f| format!("{f:.0} Hz")));
                    });
                }
            });
            let desc = "Sends your mic without cleaning, to compare. Echo cancellation and the limiter stay on";
            ui::setting(ui, icon::POWER, "Bypass", desc, |ui| {
                ui::switch(ui, &mut self.saved.params.bypass, "Bypass");
            });
        });
    }
}

/// What goes out (bars), what comes in (line) and the EQ curve (on its own scale of 18 dB each way).
fn spectrum(ui: &mut egui::Ui, m: &Meters, p: &Params) {
    let pal = ui::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 220.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 4.0, pal.graph, Stroke::new(1.0, pal.card_stroke), egui::StrokeKind::Inside);
    let x_of = |f: f32| rect.left() + rect.width() * ((f / SPEC_LO).ln() / SPEC_SPAN.ln()).clamp(0.0, 1.0);
    let y_db = |db: f32| rect.bottom() - rect.height() * ((db + 90.0) / 90.0).clamp(0.0, 1.0);
    let y_eq = |db: f32| rect.center().y - rect.height() * 0.5 * (db / 18.0).clamp(-1.0, 1.0);
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
        let x = x_of(f);
        painter.vline(x, rect.y_range(), Stroke::new(1.0, pal.grid));
        painter.text(Pos2::new(x + 4.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, label, FontId::proportional(11.0), pal.text2);
    }
    let w = rect.width() / SPEC_BINS as f32;
    for (i, &db) in m.spec_out.0.iter().enumerate() {
        let x = rect.left() + i as f32 * w;
        painter.rect_filled(Rect::from_x_y_ranges(x + 0.5..=x + w - 0.5, y_db(db)..=rect.bottom()), 1.0, pal.accent.gamma_multiply(0.8));
    }
    let input = m.spec_in.0.iter().enumerate().map(|(i, &db)| Pos2::new(rect.left() + (i as f32 + 0.5) * w, y_db(db))).collect();
    painter.add(egui::Shape::line(input, Stroke::new(1.0, pal.text2)));

    let freqs: Vec<f32> = (0..=150).map(|i| SPEC_LO * SPEC_SPAN.powf(i as f32 / 150.0)).collect();
    // Every EQ that's on, added up.
    let mut gains = vec![0.0; freqs.len()];
    let mut any = false;
    for s in p.rack.iter().flatten().filter(|s| s.on) {
        if let Fx::Eq(t) = &s.fx {
            any = true;
            gains.iter_mut().zip(dsp::eq_curve(t, &[0.0; dsp::BANDS], &freqs)).for_each(|(g, b)| *g += b);
        }
    }
    let color = if any { pal.warn } else { pal.warn.gamma_multiply(0.3) };
    let curve = freqs.iter().zip(&gains).map(|(&f, &g)| Pos2::new(x_of(f), y_eq(g))).collect();
    painter.add(egui::Shape::line(curve, Stroke::new(2.0, color)));
}
