use ratatui::prelude::*;

// Define an enum for severity levels
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    const COLOURS: [(u8, u8, u8); 4] =
        [(66, 84, 245), (41, 211, 152), (217, 148, 30), (212, 22, 8)];

    pub fn style_for(&self) -> Style {
        let styles = Self::COLOURS
            .iter()
            .map(|(r, g, b)| {
                Style::default()
                    .fg(Color::Rgb(*r, *g, *b))
                    .add_modifier(Modifier::BOLD | Modifier::ITALIC)
            })
            .collect::<Vec<Style>>();

        *match self {
            Severity::Low => &styles[0],
            Severity::Medium => &styles[1],
            Severity::High => &styles[2],
            Severity::Critical => &styles[3],
        }
    }
}

/// Work out the %ile that `n` is in out of 0..100
pub fn calculate_severity<N>(n: N) -> Severity
where
    N: Into<f64>,
{
    match n.into().clamp(0.0, 1.0) {
        x if x < 0.40 => Severity::Low,
        x if x < 0.70 => Severity::Medium,
        x if x < 0.80 => Severity::High,
        _ => Severity::Critical,
    }
}
