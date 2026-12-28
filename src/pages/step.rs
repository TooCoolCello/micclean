//! The page of a step or an effect whose controls are in panels: it hands them the meters, the
//! moving graph and the hold buttons.

use super::*;

impl App {
    pub fn step(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let Some(node) = self.page.node(&self.saved.params) else { return };
        self.step_header(ui, node);
        let slot = if let Node::Fx(i) = node { self.saved.params.rack[i] } else { None };
        if let Some(dsp::Slot { fx: Fx::Plugin { key }, .. }) = slot {
            self.fx_shown = slot.map_or(0, |s| s.id);
            return self.plugin(ui, node, key);
        }
        // Off or bypassed it measures nothing, which isn't 0 dB. Only the limiter works through Bypass.
        let runs = m.reason != "bypassed" || node == Node::Limiter;
        let on = self.is_on(node) != Some(false) && runs;
        let quiet = FxMeter { level_db: -120.0, ..FxMeter::default() };
        let (id, [fx, now]) = match node {
            Node::Fx(i) => (slot.map_or(0, |s| s.id), if on { [m.fx[i], self.slow.m.fx[i]] } else { [quiet; 2] }),
            _ => (0, Default::default()),
        };
        let comp = if let Some(dsp::Slot { fx: Fx::Comp(c), .. }) = slot { Some(c) } else { None };
        // The number tells the steps apart.
        let (of, level, change) = match node {
            Node::Gate => (u32::MAX, m.gate_level_db, m.gate_gain_db),
            Node::Level => (u32::MAX - 1, m.agc_voice_db.unwrap_or(-120.0), m.agc_db),
            Node::Limiter => (u32::MAX - 2, m.out_db + m.lim_db, -m.lim_db),
            _ => (id, fx.level_db, fx.change_db),
        };
        // An effect's meter is at 0 until it hears something, and while it's compared.
        let measured = if let Node::Fx(_) = node { on && level != 0.0 } else { runs };
        let (level, change) = if measured { (level, change) } else { (-120.0, 0.0) };
        // Make-up and mix come after the compressor's gain.
        let after = comp.filter(|_| measured).map_or(level + change, |c| dsp::comp_out_db(&c, &fx));
        self.trace.push(of, m.frames, level, change, after);
        self.trace.off = !on;
        self.fx_shown = id;
        let mut cx = panels::Cx {
            m,
            slow: &self.slow.m,
            fx,
            now,
            id,
            on,
            trace: &self.trace,
            scope: &self.scope,
            can_hear: self.saved.devices.monitor.is_some(),
            heard: self.listen_shown,
            listen: &mut self.listen_hold,
        };
        let pr = &mut self.saved.params;
        // Every one of these keeps its graph in place and scrolls the controls under it. Two of a kind
        // are two pages: what is typed or open on one isn't on the other.
        let mut learn = false;
        ui.push_id(of, |ui| match node {
            Node::Noise => learn = panels::noise(ui, pr, &mut self.saved.profiles.noises, &mut cx),
            Node::Gate => panels::gate(ui, pr, &self.pitch_hist, &mut cx),
            Node::Level => panels::level(ui, pr, &self.agc_hist, &mut cx),
            Node::Limiter => panels::limiter(ui, &mut pr.limiter, &mut cx),
            Node::Fx(i) => match pr.rack[i].as_mut().map(|s| &mut s.fx) {
                Some(Fx::Eq(t)) => {
                    self.eq_ui.owner = self.hwnd;
                    panels::eq(ui, &mut self.eq_ui, t, &mut cx);
                }
                Some(Fx::Air(a)) => panels::air(ui, a, &mut cx),
                Some(Fx::Deess(d)) => panels::deess(ui, d, &mut cx),
                Some(Fx::Warmth(w)) => panels::warmth(ui, w, &mut cx),
                Some(Fx::Comp(c)) => panels::comp(ui, c, &mut cx),
                Some(Fx::Plugin { .. }) | None => {}
            },
            Node::Input | Node::Echo | Node::Output => {}
        });
        if learn {
            self.goto(Page::Learn);
        }
    }
}
