use super::{
    Board, Navigation, Page,
    view::{LAVENDER, MUTED, row},
};
use crate::ui;
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
};

pub(super) fn navigate(code: KeyCode, focused: bool, first: bool) -> Option<Navigation> {
    use KeyCode::*;
    match code {
        Up | Char('k') if !focused && first => Some(Navigation::Focus),
        Down | Enter | Esc | Char('j') if focused => Some(Navigation::List),
        BackTab | Left => Some(Navigation::Previous),
        Tab | Right => Some(Navigation::Next),
        _ => None,
    }
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, b: &Board, counts: [usize; 2]) -> Rect {
    let mut bar = Line::default();
    for (i, page) in Page::ALL.into_iter().enumerate() {
        let mut label = if area.width < 50 {
            ["Tests", "Data", "Presets", "Servers", "Config"][i].to_owned()
        } else {
            page.name().to_owned()
        };
        if area.width >= 65 && i < 2 {
            label += &format!(" {}", counts[i]);
        }
        let item = if page == b.page {
            let active = Span::raw(format!(" {label} ")).fg(LAVENDER).bold();
            if b.nav {
                active.reversed()
            } else {
                active.underlined()
            }
        } else {
            Span::raw(format!(" {label} ")).fg(MUTED)
        };
        bar += item;
        if area.width >= 55 {
            bar += Span::raw(" ");
        }
    }
    if bar.width() > area.width as usize {
        bar = Line::from(format!("‹  {}  ›", b.page.name()).fg(ui::BLUE).bold());
        if b.nav {
            bar = bar.reversed();
        }
    }
    frame.render_widget(bar, row(area, 0));
    Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    )
}
