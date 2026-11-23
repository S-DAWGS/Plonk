//! Viewport display modes. The projected scene remains pickable in every mode.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    #[default]
    ShadedEdges,
    Shaded,
    Wireframe,
    Xray,
    Clay,
}

impl DisplayMode {
    pub const ALL: [Self; 5] = [
        Self::ShadedEdges,
        Self::Shaded,
        Self::Wireframe,
        Self::Xray,
        Self::Clay,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ShadedEdges => "Shaded with edges",
            Self::Shaded => "Shaded",
            Self::Wireframe => "Wireframe",
            Self::Xray => "X-ray",
            Self::Clay => "Clay",
        }
    }

    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|&mode| mode == self).unwrap();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn toolbar(&mut self, ctx: &egui::Context, viewport: egui::Rect) {
        egui::Area::new(egui::Id::new("display-toolbar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(egui::pos2(viewport.right() - 12., viewport.top() + 12.))
            .show(ctx, |ui| {
                egui::Frame::popup(&ctx.style())
                    .inner_margin(4.)
                    .show(ui, |ui| {
                        egui::ComboBox::from_id_source("viewport-display")
                            .width(128.)
                            .selected_text(self.label())
                            .show_ui(ui, |ui| {
                                for mode in Self::ALL {
                                    ui.selectable_value(self, mode, mode.label());
                                }
                            })
                            .response
                            .on_hover_text("Display mode · Option–Z");
                    });
            });
    }
}
