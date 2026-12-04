//! Drawing. Top left: the current view, top right: logs, bottom: command entry.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style, Stylize as _},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use tracing::Level;

use crate::{
    app::{App, LogEntry},
    commands,
};

const MAX_COMPLETIONS: usize = 10;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [top, bottom] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).areas(frame.area());
    let [view, logs] =
        Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(top);

    draw_view(frame, app, view);
    draw_logs(frame, app, logs);
    draw_input(frame, app, bottom);
}

fn block(title: impl Into<Line<'static>>) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title.into().bold())
}

fn short_id(id: impl ToString) -> String {
    id.to_string().chars().take(10).collect()
}

fn draw_view(frame: &mut Frame, app: &App, area: Rect) {
    let dim = Style::new().fg(Color::DarkGray);
    let mut lines = Vec::new();

    let title = match (app.open, app.open_list()) {
        (None, _) => {
            if !app.lists_loaded {
                lines.push(Line::styled("loading…", dim));
            } else if app.lists.is_empty() {
                lines.push(Line::styled("no shopping lists, try `new <name>`", dim));
            }
            for (index, list) in app.lists.iter().enumerate() {
                let done = list
                    .inner
                    .items
                    .values()
                    .filter(|item| item.completed_at.is_some())
                    .count();
                lines.push(Line::from(vec![
                    Span::styled(format!("{:>2}. ", index + 1), dim),
                    Span::raw(list.inner.name.clone()).bold(),
                    Span::styled(
                        format!(
                            "  {done}/{} done  {}",
                            list.inner.items.len(),
                            short_id(list.id)
                        ),
                        dim,
                    ),
                ]));
            }
            " shopping lists ".to_owned()
        }
        (Some(id), None) => {
            lines.push(Line::styled(
                format!("{id} isn't available right now (it may be restarting)"),
                dim,
            ));
            lines.push(Line::styled("`close` goes back to the shopping lists", dim));
            format!(" {} ", short_id(id))
        }
        (Some(_), Some(list)) => {
            lines.push(Line::styled(list.id.to_string(), dim));
            let (incomplete, completed) = commands::ordered_items(&list.inner);
            if incomplete.is_empty() && completed.is_empty() {
                lines.push(Line::styled("no items, try `add <item>`", dim));
            }
            for (number, item) in incomplete.iter().chain(&completed).enumerate() {
                if number == incomplete.len() {
                    lines.push(Line::styled("── completed ──", dim));
                }
                let done = item.completed_at.is_some();
                let name = if done {
                    Span::styled(item.name.clone(), dim.add_modifier(Modifier::CROSSED_OUT))
                } else {
                    Span::raw(item.name.clone())
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{:>2}. ", number + 1), dim),
                    Span::raw(if done { "[x] " } else { "[ ] " }),
                    name,
                ]));
            }
            format!(" {} ", list.inner.name)
        }
    };

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block(title)),
        area,
    );
}

fn entry_lines(entry: &LogEntry) -> Vec<Line<'static>> {
    let (style, prefix, text) = match entry {
        LogEntry::Log { level, text } => {
            let style = match *level {
                Some(Level::ERROR) => Style::new().fg(Color::Red),
                Some(Level::WARN) => Style::new().fg(Color::Yellow),
                Some(Level::INFO) => Style::new(),
                Some(Level::DEBUG) => Style::new().fg(Color::Blue),
                _ => Style::new().fg(Color::DarkGray),
            };
            (style, "", text)
        }
        LogEntry::Command(text) => (Style::new().fg(Color::Cyan).bold(), "› ", text),
        LogEntry::Output(text) => (Style::new().fg(Color::Green), "", text),
        LogEntry::Error(text) => (Style::new().fg(Color::Red).bold(), "", text),
    };
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let prefix = if index == 0 { prefix } else { "" };
            Line::styled(format!("{prefix}{line}"), style)
        })
        .collect()
}

fn draw_logs(frame: &mut Frame, app: &mut App, area: Rect) {
    let mut title = vec![Span::raw(" logs ").bold()];
    title.push(Span::styled(
        format!("[{}] ", app.filter()),
        Style::new().fg(Color::DarkGray),
    ));
    let block = block(Line::from(title));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let height = inner.height as usize;
    app.log_height = height;
    if inner.width == 0 || height == 0 {
        return;
    }

    // Only lay out as much of the tail as is needed to fill the pane.
    let wanted = height + app.log_scroll;
    let mut chunks = Vec::new();
    let mut total = 0;
    for entry in app.log.iter().rev() {
        let lines = entry_lines(entry);
        total += Paragraph::new(lines.clone())
            .wrap(Wrap { trim: false })
            .line_count(inner.width);
        chunks.push(lines);
        if total >= wanted {
            break;
        }
    }
    app.log_scroll = app.log_scroll.min(total.saturating_sub(height));
    let skip = total.saturating_sub(height + app.log_scroll);
    let lines: Vec<Line> = chunks.into_iter().rev().flatten().collect();

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((u16::try_from(skip).unwrap_or(u16::MAX), 0)),
        inner,
    );

    if app.log_scroll > 0 {
        let note = format!(
            " ↓ {} more lines below, ctrl+end to follow ",
            app.log_scroll
        );
        let width = (note.chars().count() as u16).min(area.width);
        let at = Rect {
            x: area.right().saturating_sub(width + 1),
            y: area.bottom().saturating_sub(1),
            width,
            height: 1,
        };
        frame.render_widget(Line::styled(note, Style::new().reversed()), at);
    }
}

fn draw_input(frame: &mut Frame, app: &App, area: Rect) {
    let context = match (app.open, app.open_list()) {
        (None, _) => "home".to_owned(),
        (Some(_), Some(list)) => list.inner.name.clone(),
        (Some(id), None) => short_id(id),
    };
    let mut title = vec![
        Span::raw(" command ").bold(),
        Span::raw(format!("[{context}] ")),
    ];
    if app.running > 0 {
        title.push(Span::styled(
            format!("running {}… ", app.running),
            Style::new().fg(Color::Yellow),
        ));
    }
    let command = app.input.split_whitespace().next().unwrap_or("");
    let usage = commands::spec(command)
        .map(|spec| format!(" {} — {} ", spec.usage(), spec.about))
        .unwrap_or_default();
    let block = block(Line::from(title))
        .title_top(Line::styled(usage, Style::new().fg(Color::DarkGray)).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    const PROMPT: &str = "› ";
    let prompt_width = PROMPT.chars().count() as u16;
    let room = inner.width.saturating_sub(prompt_width + 1) as usize;
    let cursor_col = app.input[..app.cursor].chars().count();
    let offset = cursor_col.saturating_sub(room);
    let visible: String = app.input.chars().skip(offset).collect();
    frame.render_widget(
        Line::from(vec![
            Span::styled(PROMPT, Style::new().fg(Color::Cyan)),
            Span::raw(visible),
        ]),
        inner,
    );
    frame.set_cursor_position(Position::new(
        inner.x + prompt_width + (cursor_col - offset) as u16,
        inner.y,
    ));

    if app.show_completions() {
        let start_col = app.input[..app.completion_start].chars().count();
        let x = inner.x + prompt_width + start_col.saturating_sub(offset) as u16;
        draw_completions(frame, app, x.saturating_sub(1), area.y);
    }
}

fn draw_completions(frame: &mut Frame, app: &App, x: u16, bottom: u16) {
    let count = app.completions.len();
    // Keep the selection inside the visible window.
    let first = app
        .completion_selected
        .saturating_sub(MAX_COMPLETIONS - 1)
        .min(count.saturating_sub(MAX_COMPLETIONS));
    let shown = &app.completions[first..count.min(first + MAX_COMPLETIONS)];

    let label_width = shown
        .iter()
        .map(|c| c.label.chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<Line> = shown
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let mut line = Line::from(vec![
                Span::raw(format!("{:label_width$}", candidate.label)),
                Span::styled(
                    if candidate.hint.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", candidate.hint)
                    },
                    Style::new().fg(Color::DarkGray),
                ),
            ]);
            if first + index == app.completion_selected {
                line = line.style(Style::new().reversed());
            }
            line
        })
        .collect();

    let frame_area = frame.area();
    let width = lines
        .iter()
        .map(|line| line.width() as u16)
        .max()
        .unwrap_or(0)
        .saturating_add(2)
        .min(frame_area.width);
    let height = (lines.len() as u16 + 2).min(bottom);
    let x = x.min(frame_area.width.saturating_sub(width));
    let area = Rect {
        x,
        y: bottom.saturating_sub(height),
        width,
        height,
    };
    let title = if count > shown.len() {
        format!(" {}/{count} ", app.completion_selected + 1)
    } else {
        String::new()
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(Color::Cyan))
                .title(title),
        ),
        area,
    );
}
