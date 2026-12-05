use egui::{Context, RichText, ScrollArea, Ui, Window};

const ROADMAP: &str = include_str!("../../../ROADMAP.md");

pub(crate) fn show(ctx: &Context, open: &mut bool) {
    if !*open {
        return;
    }
    Window::new("Plonk Roadmap")
        .open(open)
        .default_width(500.0)
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() * 0.7).max(100.0))
                .show(ui, |ui| body(ui, ROADMAP));
        });
}

fn body(ui: &mut Ui, markdown: &str) {
    for line in markdown.lines().map(str::trim) {
        if let Some(heading) = line.strip_prefix("## ") {
            ui.heading(heading);
        } else if let Some(item) = line.strip_prefix("- ") {
            let clean = item.replace("**", "").replace('`', "");
            ui.label(format!("• {clean}"));
        } else if let Some(row) = line.strip_prefix('|').and_then(|s| s.strip_suffix('|')) {
            if let Some((area, details)) = row.split_once('|') {
                let area = area.trim();
                if area != "Area" && !area.starts_with("---") {
                    ui.label(RichText::new(area).strong());
                    ui.label(details.trim());
                }
            }
        } else if line.is_empty() {
            ui.add_space(5.0);
        } else if !line.starts_with("# ") {
            let text = line.replace("[CONTRIBUTING.md](CONTRIBUTING.md)", "CONTRIBUTING.md");
            ui.label(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roadmap_opens_with_the_repository_content() {
        let ctx = Context::default();
        let mut open = true;
        let output = ctx.run(egui::RawInput::default(), |ctx| show(ctx, &mut open));
        assert!(open);
        assert!(!output.shapes.is_empty());
        assert!(ROADMAP.contains("User Testing"));
    }
}
