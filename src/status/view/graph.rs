use super::*;
use ratatui::widgets::canvas::{Canvas, Line as Segment};

impl Graph {
    fn title(self) -> Line<'static> {
        match self {
            Graph::Llr => title("LLR history"),
            Graph::Elo => title("Elo history"),
            Graph::Rate => title("Games per second"),
            Graph::Hourly => title("Games per hour"),
            Graph::Generated => title("Generated games"),
            Graph::Results => {
                title("Results over time")
                    + " Wins ".fg(ui::GREEN)
                    + " Draws ".fg(ui::BLUE)
                    + " Losses ".fg(ui::RED)
            }
        }
    }
}

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    history: &History,
    chart: Chart,
    bounds: Option<(f64, f64)>,
) {
    let graph = chart.graph;
    let mut heading = graph.title();
    if let Some(window) = chart.window {
        heading += format!(" {} ", window.label()).fg(LAVENDER);
    }
    let area = panel(frame, area, heading);
    if area.height < 3 || area.width < 18 {
        return;
    }
    let Some(last) = history.points.back() else {
        return;
    };
    let mut data = [Vec::new(), Vec::new(), Vec::new()];
    let points = &history.points;
    let first = points.partition_point(|p| {
        chart
            .window
            .is_some_and(|w| !w.includes(last.at.duration_since(p.at)))
    });
    for p in points.range(first..) {
        let x = -last.at.duration_since(p.at).as_secs_f64();
        let y = match graph {
            Graph::Llr => p.llr,
            Graph::Elo => p.elo,
            Graph::Rate => p.rate,
            Graph::Hourly => p.hourly(),
            Graph::Generated => Some(p.games as f64),
            Graph::Results => {
                let [l, d, w] = p.tri;
                let total = (l as f64 + d as f64 + w as f64) / 100.;
                if total > 0.0 {
                    for (line, n) in data.iter_mut().zip([w, d, l]) {
                        line.push((x, n as f64 / total));
                    }
                }
                None
            }
        };
        if let Some(y) = y {
            data[0].push((x, y));
        }
    }
    if data[0].is_empty() {
        let message = if matches!(graph, Graph::Rate | Graph::Hourly) {
            "Measuring game speed…"
        } else {
            "Waiting for results…"
        };
        frame.render_widget(
            Line::from(message.fg(MUTED)).centered(),
            row(area, area.height / 2),
        );
        return;
    }

    let elapsed = -data[0][0].0;
    let (min, max) = data[0]
        .iter()
        .map(|p| p.1)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| {
            (lo.min(y), hi.max(y))
        });
    let bounds = bounds.filter(|(lo, hi)| graph == Graph::Llr && lo < hi);
    let (low, high) = match (graph, bounds) {
        (Graph::Results, _) => (0., 100.),
        (Graph::Rate | Graph::Hourly, _) => (0., (max * 1.08).max(1.0)),
        (Graph::Generated, _) => {
            let pad = ((max - min) * 0.12).max(1.);
            ((min - pad).max(0.), max + pad)
        }
        (_, Some(bounds)) => bounds,
        _ => {
            let pad = ((max - min) * 0.12).max(0.5);
            (min - pad, max + pad)
        }
    };
    let label = |v: f64| match graph {
        Graph::Results => format!("{v:.0}%"),
        Graph::Rate => format!("{v:.1}"),
        Graph::Hourly | Graph::Generated => count(v.round() as u64),
        _ => format!("{v:+.2}"),
    };
    let axis = label(high).len().max(label(low).len()).min(10) as u16 + 1;
    let plot = Rect::new(area.x + axis, area.y, area.width - axis, area.height - 1);
    // A Braille character contains four dot rows. Project the guides and last
    // point onto the same grid as the curve, even on very short terminals.
    let y = |value: f64| {
        let ratio = ((high - value) / (high - low)).clamp(0., 1.);
        (ratio * (f64::from(plot.height) * 4. - 1.)) as u16 / 4
    };
    let zero = (y(0.) > 0 && y(0.) < plot.height - 1).then_some(0.);
    for v in [high, low].into_iter().chain(zero) {
        let i = y(v);
        let color = if bounds.is_some() {
            tone(Some(v))
        } else {
            MUTED
        };
        let caption = format!("{:>n$} ", label(v), n = axis as usize - 1);
        frame.render_widget(
            Line::from(caption.fg(color)) + "┄".repeat(plot.width as usize).fg(RULE),
            row(area, i),
        );
    }

    let colors = if graph == Graph::Results {
        [ui::GREEN, ui::BLUE, ui::RED]
    } else {
        [LAVENDER; 3]
    };
    let canvas = Canvas::default()
        .x_bounds([-elapsed.max(0.001), 0.])
        .y_bounds([low, high])
        .paint(|ctx| {
            for (points, color) in data.iter().zip(colors) {
                for pair in points.windows(2) {
                    ctx.draw(&Segment {
                        x1: pair[0].0,
                        y1: pair[0].1.clamp(low, high),
                        x2: pair[1].0,
                        y2: pair[1].1.clamp(low, high),
                        color,
                    });
                }
            }
        });
    frame.render_widget(canvas, plot);
    for (points, color) in data.iter().zip(colors) {
        if let Some((_, v)) = points.last() {
            frame.render_widget(
                Line::from("●".fg(color).bold()).right_aligned(),
                row(plot, y(*v)),
            );
        }
    }
    let time = if data[0].len() == 1 {
        "First sample".into()
    } else {
        format!("−{}", duration(elapsed.round() as u64))
    };
    let axis = columns(
        Line::from(time.fg(MUTED)),
        Line::from("latest".fg(MUTED)),
        plot.width as usize,
    );
    frame.render_widget(axis, Rect::new(plot.x, plot.bottom(), plot.width, 1));
}
