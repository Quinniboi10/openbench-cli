use super::{
    Board, Navigation, Page,
    view::{LAVENDER, MUTED, RULE, row},
};
use crate::ui;
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
    widgets::{Block, Borders},
};

pub(super) fn navigate(code: KeyCode, focused: bool, first: bool) -> Option<Navigation> {
    use KeyCode::*;
    match code {
        Left if !focused => Some(Navigation::Focus),
        Up | Char('k') if !focused && first => Some(Navigation::Focus),
        Right | Enter | Esc if focused => Some(Navigation::List),
        Up | Char('k') if focused => Some(Navigation::Previous),
        Down | Char('j') if focused => Some(Navigation::Next),
        BackTab => Some(Navigation::Previous),
        Tab => Some(Navigation::Next),
        _ => None,
    }
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, b: &Board, counts: [usize; 2]) -> Rect {
    if area.width < 60 || area.height < 7 {
        let mut label = Line::from(format!(" ☰  {} ", b.page.name()).fg(LAVENDER).bold());
        if b.nav {
            label = label.reversed() + "  ↑↓ Move   Enter Open".fg(ui::BLUE);
        }
        frame.render_widget(label, row(area, 0));
        return Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
    }
    let width = if area.width >= 90 { 18 } else { 13 };
    let rail = Rect::new(area.x, area.y, width, area.height);
    frame.render_widget(
        Block::default().borders(Borders::RIGHT).border_style(RULE),
        rail,
    );
    let expanded = area.height >= 13;
    let mut y = u16::from(expanded);
    for (i, page) in Page::ALL.into_iter().enumerate() {
        if expanded && i == 2 {
            y += 1;
        }
        let active = b.page == page;
        let mut label = if active {
            "› ".to_owned()
        } else {
            "  ".to_owned()
        };
        label += page.name();
        if width == 18 && i < 2 {
            label = format!("{label:<11}{:>4}", counts[i]);
        }
        let mut item = Span::raw(format!("{label:<w$}", w = usize::from(width - 2)));
        if active {
            item = item.fg(LAVENDER).bold();
            if b.nav {
                item = item.reversed();
            }
        } else {
            item = item.fg(MUTED);
        }
        frame.render_widget(Line::from(item), row(rail, y));
        y += if expanded { 2 } else { 1 };
    }
    if area.height > y + 2 {
        let hint = if b.nav { " → Page" } else { " ← Sidebar" };
        frame.render_widget(Line::from(hint.fg(ui::BLUE)), row(rail, area.height - 1));
    }
    Rect::new(
        area.x + width + 1,
        area.y,
        area.width - width - 1,
        area.height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrows_move_between_the_sidebar_and_the_selected_page() {
        use KeyCode::*;
        assert!(matches!(
            navigate(Left, false, false),
            Some(Navigation::Focus)
        ));
        assert!(matches!(navigate(Down, true, true), Some(Navigation::Next)));
        assert!(matches!(
            navigate(Up, true, true),
            Some(Navigation::Previous)
        ));
        assert!(matches!(
            navigate(Right, true, true),
            Some(Navigation::List)
        ));
    }
}
