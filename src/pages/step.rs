//! The page of a step or an effect whose controls are in panels: it hands them the meters, the
//! moving graph and the hold buttons.

use super::*;

impl App {
    pub fn step(&mut self, ui: &mut egui::Ui, m: &Meters) {
        let Some(node) = self.page.node(&self.saved.params) else { return };
        self.step_header(ui, node, m);
        let slot = if let Node::Fx(i) = node { self.saved.params.rack[i] } else { None };
        if let Some(dsp::Slot { fx: Fx::Plugin { key }, .. }) = slot {
            self.fx_shown = slot.map_or(0, |s| s.id);
            return self.plugin(ui, node, key);
        }
        // Off or bypassed it measures nothing, which isn't 0 dB.
        let on = self.is_on(node) != Some(false) && m.reason != "bypassed";
        let quiet = FxMeter { level_db: -120.0, ..FxMeter::default() };
        let (id, fx) = match node {
            Node::Fx(i) => (slot.map_or(0, |s| s.id), if on { m.fx[i] } else { quiet }),
            _ => (0, FxMeter::default()),
        };
        // The number tells the steps apart.
        let (of, level, change) = match node {
            Node::Gate => (u32::MAX, m.gate_level_db, m.gate_gain_db),
            Node::Level => (u32::MAX - 1, m.agc_voice_db.unwrap_or(-120.0), m.agc_db),
            Node::Limiter => (u32::MAX - 2, m.out_db + m.lim_db, -m.lim_db),
            _ => (id, fx.level_db, fx.change_db),
        };
        let measured = on || !matches!(node, Node::Fx(_)) && m.reason != "bypassed";
        let (level, change) = if measured { (level, change) } else { (-120.0, 0.0) };
        self.trace.push(of, m.frames, level, change);
        self.fx_shown = id;
        let mut cx = panels::Cx {
            m,
            fx,
            id,
            on,
            trace: &self.trace,
            scope: &self.scope,
            can_hear: self.saved.devices.monitor.is_some(),
            heard: self.listen_shown,
            listen: &mut self.listen_hold,
        };
        let pr = &mut self.saved.params;
        // These keep their graph in place and scroll only the controls under it.
        match node {
            Node::Noise => {
                if panels::noise(ui, pr, &mut self.saved.profiles.noises, &mut cx) {
                    self.goto(Page::Learn);
                }
                return;
            }
            Node::Level => return panels::level(ui, pr, &self.agc_hist, &mut cx),
            Node::Fx(i) => match pr.rack[i].as_mut().map(|s| &mut s.fx) {
                Some(Fx::Air(a)) => return panels::air(ui, a, &mut cx),
                Some(Fx::Deess(d)) => return panels::deess(ui, d, &mut cx),
                Some(Fx::Warmth(w)) => return panels::warmth(ui, w, &mut cx),
                _ => {}
            },
            _ => {}
        }
        frame::scroll(ui, |ui| match node {
            Node::Gate => panels::gate(ui, pr, &self.pitch_hist, &mut cx),
            Node::Limiter => panels::limiter(ui, &mut pr.limiter, &mut cx),
            Node::Fx(i) => {
                if let Some(s) = &mut pr.rack[i] {
                    self.eq_ui.owner = self.hwnd;
                    panels::effect(ui, &mut s.fx, &mut self.eq_ui, &mut cx);
                }
            }
            _ => {}
        });
    }
}
