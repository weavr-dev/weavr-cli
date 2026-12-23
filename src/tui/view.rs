//! Draws the terminal interface (§4): workspaces on the left, the open one's tabs above its
//! panes, a status bar at the bottom.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use weavr_types::SessionId;

use super::app::{App, PaneSession};
use super::hits::{self, Target, clip};
use super::pane_widget::draw_screen;
use super::shown::NAMES_FROM;
use super::theme::{Colours, Theme};
use super::watch::Mark;
use crate::messages::Messages;

pub fn render(app: &App, frame: &mut Frame<'_>) {
    let messages = &app.texts;
    let area = frame.area();
    if area.height < 3 {
        return;
    }
    let banner = !app.lost.is_empty();
    let panes = app.panes(area);
    let windows = app.window_area(area);
    frame.buffer_mut().set_style(area, app.theme.base());
    app.render_column(frame, area);
    render_tabs(app, frame, area);
    app.render_burger(frame, area);
    if banner {
        let text = messages.fmt("tui.banner_lost", &[("aliases", &app.lost.join(", "))]);
        frame.render_widget(
            Paragraph::new(text).style(app.theme.warning()),
            Rect {
                y: area.y,
                height: 1,
                ..panes
            },
        );
    }
    render_panes(app, frame, area, messages);
    app.render_status(frame, area);
    render_card(app, frame, area);
    app.render_note(frame, area, &app.theme);
    app.render_offer(frame, area);
    app.render_toasts(frame, area);
    if app.help {
        app.render_help(frame, windows);
    }
    if !app.help {
        app.render_welcome(frame, area);
    }
    app.render_sheet(frame, area);
    if let Some(overlay) = &app.overlay {
        overlay.render(frame, windows, &app.theme);
    }
    // Last: nothing may cover it.
    if let Some(marker) = app.marker(area) {
        marker.draw(frame, &app.theme);
    }
    if app.colours == Colours::None {
        // The terminal library writes a change of colour as `ESC [ ; m` then, which would also
        // take bold and reversed away; so there is none to write.
        for cell in &mut frame.buffer_mut().content {
            cell.set_fg(Color::Reset).set_bg(Color::Reset);
        }
    }
}

/// A teammate's question over the panes (`conversation-2`).
fn render_card(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let Some(card) = app.card(area) else { return };
    frame.render_widget(Clear, card.outer);
    let title = Line::styled(format!(" {} ", card.title), app.theme.warning());
    let block = Block::bordered()
        .border_type(BorderType::Double)
        .title(title)
        .border_style(app.theme.warning_line());
    frame.render_widget(block.style(app.theme.raised()), card.outer);
    for (rect, text) in card.rows {
        frame.render_widget(Paragraph::new(text), rect);
    }
    let button = app.theme.accent_fill();
    for (rect, label, _) in card.buttons {
        frame.render_widget(Paragraph::new(label).style(button), rect);
    }
}

/// How a stage's sign is coloured; the sign itself tells it too (WR-UI-02).
pub(super) fn stage_style(stage: Option<Mark>, theme: &Theme) -> Style {
    match stage {
        Some(Mark::Waiting) => theme.warning_sign(),
        Some(Mark::Failed) => theme.shared(),
        Some(Mark::Done) => theme.done_sign(),
        Some(_) => theme.working_sign(),
        None => Style::default(),
    }
}

/// The workspaces, the running sessions no pane shows, then the open agents.
/// The open workspace's tabs, above its panes (W-3).
fn render_tabs(app: &App, frame: &mut Frame<'_>, area: Rect) {
    for (rect, target) in app.tab_bar(area) {
        let line = match target {
            Target::Tab(index) => {
                let text = clip(
                    &app.tab_text(index, area.width),
                    rect.width.saturating_sub(2),
                );
                let sign = app
                    .tab_sign(index)
                    .filter(|(sign, _)| text.ends_with(*sign));
                let label = text.len() - sign.map_or(0, |(sign, _)| sign.len_utf8());
                let (label, sign_text) = text.split_at(label);
                // The open tab has a colour of its own, which its sign keeps.
                let style = match index == app.layout.active_tab {
                    true => Style::default(),
                    false => stage_style(sign.and_then(|(_, mark)| mark), &app.theme),
                };
                let line = Line::from(vec![
                    Span::raw(format!(" {label}")),
                    Span::styled(sign_text.to_owned(), style),
                    Span::raw(" "),
                ]);
                if index == app.layout.active_tab {
                    line.style(app.theme.accent_fill())
                } else {
                    line
                }
            }
            Target::EarlierTab => Line::styled("‹", app.theme.accent()),
            Target::LaterTab => Line::styled("›", app.theme.accent()),
            _ => Line::styled(app.labels.new_tab.as_str(), app.theme.accent()),
        };
        frame.render_widget(Paragraph::new(line), rect);
    }
}

fn render_panes(app: &App, frame: &mut Frame<'_>, whole: Rect, messages: &Messages) {
    let area = app.panes(whole);
    let Some(tab) = app.layout.active() else {
        app.render_empty(frame, area, false);
        return;
    };
    for shown in app.shown_panes(whole) {
        let (pane, rect, inner) = (shown.pane, shown.outer, shown.inner);
        let focused = pane == tab.focus;
        let session = app.session_in(pane).and_then(|id| app.sessions.get(id));
        let stage = app
            .session_in(pane)
            .and_then(|id| app.agents.mark(id.as_str()));
        let buttons = if focused && shown.bordered() {
            hits::pane_buttons(rect, pane, &app.labels)
        } else {
            Vec::new()
        };
        let shared = app
            .session_in(pane)
            .filter(|_| session.is_some_and(|s| s.ended.is_none()))
            .is_some_and(|id| app.shares.shared(id.as_str()));
        let end = buttons.first().map_or(rect.right() - 1, |(r, _)| r.x);
        let room = end.saturating_sub(rect.x + if shared { 3 } else { 1 });
        let title = match (app.session_in(pane), session) {
            (Some(id), Some(s)) => {
                let told = app.ended_line(&shown).is_some_and(|l| l.says_how);
                let narrow = whole.width < NAMES_FROM;
                pane_title(app, (id, s), room, narrow, told)
            }
            _ => " — ".to_owned(),
        };
        // The focused pane is told apart by its thick border too, not by colour alone.
        let (border, kind) = if focused {
            (app.theme.focus(), BorderType::Thick)
        } else {
            (app.theme.border(), BorderType::Plain)
        };
        // Only a session waiting for its owner stands out; the rest stay calm.
        let title = match stage {
            Some(Mark::Waiting) => Line::styled(title, app.theme.warning()),
            _ => Line::styled(title, Style::default().fg(app.theme.text)),
        };
        let title = match shared {
            true => {
                let mut spans = vec![Span::styled(" ●", app.theme.shared())];
                let style = title.style;
                spans.extend(title.spans.into_iter().map(|s| s.patch_style(style)));
                Line::from(spans)
            }
            false => title,
        };
        let block = Block::bordered()
            .title(title)
            .border_type(kind)
            .border_style(border);
        let by_browser = app
            .session_in(pane)
            .is_some_and(|id| app.sized_by_browser(id));
        let block = match by_browser {
            true => {
                let text = format!(" {} ", messages.get("tui.pane_browser_size"));
                block.title_bottom(Line::styled(text, app.theme.warning()))
            }
            false => block,
        };
        if shown.bordered() {
            frame.render_widget(block, rect);
        }
        for (button, target) in buttons {
            let label = match target {
                Target::PaneMenu(_) => &app.labels.menu,
                _ => &app.labels.close,
            };
            frame.render_widget(
                Paragraph::new(label.as_str()).style(app.theme.accent()),
                button,
            );
        }
        match session {
            Some(s) => {
                // The program's own ground, whatever the interface paints around it.
                frame.render_widget(Clear, inner);
                draw_screen(s.parser.screen(), inner, frame.buffer_mut());
                if let Some(selection) = app
                    .selection
                    .as_ref()
                    .filter(|sel| app.session_in(pane) == Some(&sel.session))
                {
                    highlight(selection, inner, frame);
                }
                if let Some(id) = app.session_in(pane) {
                    app.light_up(id, inner, frame);
                }
                if focused && s.ended.is_none() && app.overlay.is_none() {
                    let (row, col) = s.parser.screen().cursor_position();
                    if row < inner.height && col < inner.width {
                        frame.set_cursor_position(Position::new(inner.x + col, inner.y + row));
                    }
                }
            }
            None => app.render_empty(frame, inner, true),
        }
        app.render_ended(frame, &shown);
    }
}

/// `api · waiting for you · Claude Code — refunds`, as much of it as fits in `room` columns;
/// what does not is left out from the right.
/// `told`: how its program ended stands below it already.
fn pane_title(
    app: &App,
    (id, session): (&SessionId, &PaneSession),
    room: u16,
    narrow: bool,
    told: bool,
) -> String {
    let messages = &app.texts;
    let scrolled = session.parser.screen().scrollback();
    let state = match session.ended {
        Some(_) if told => None,
        Some(None) => Some(messages.get("tui.pane_ended")),
        Some(Some(code)) => Some(messages.fmt("tui.pane_exited", &[("code", &code.to_string())])),
        None if scrolled > 0 => {
            Some(messages.fmt("tui.scrolled", &[("lines", &scrolled.to_string())]))
        }
        None => None,
    };
    let mut title = format!(" {}", app.full_name(id, &session.alias));
    let mut rest = Vec::new();
    if narrow {
        let sign = app.agents.mark(id.as_str()).map(Mark::symbol);
        let sign = sign.map_or_else(String::new, |s| format!(" {s}"));
        title = format!("{sign} {}", app.name_of(id).unwrap_or(&session.alias));
    } else if let Some((at, all)) = app.alone().filter(|_| app.terminal_in_focus() == Some(id)) {
        let numbers = [("at", &*at.to_string()), ("all", &*all.to_string())];
        rest.push(format!(" · {}", messages.fmt("tui.alone.title", &numbers)));
    }
    if let Some(state) = state {
        rest.push(format!(" — {state}"));
    } else if !narrow {
        let seen = app.agents.of(id.as_str());
        let stage = seen.and_then(|s| s.mark);
        rest.extend(stage.map(|s| format!(" · {}", messages.get(s.key()))));
        let tool = seen.map(|s| s.agent.as_str()).filter(|a| !a.is_empty());
        rest.extend(tool.map(|t| format!(" · {t}")));
        rest.extend(app.descriptions.get(id).map(|d| format!(" — {d}")));
    }
    for part in rest {
        let left = room.saturating_sub(hits::width(&title) + 1);
        if hits::width(&part) > left {
            // The beginning of a description still says something.
            if part.starts_with(" — ") && left >= 12 {
                title.push_str(&clip(&part, left));
            }
            break;
        }
        title.push_str(&part);
    }
    format!("{} ", clip(&title, room.saturating_sub(1)))
}

/// Shows the selected cells of a pane reversed (F-7).
fn highlight(selection: &super::app::Selection, inner: Rect, frame: &mut Frame<'_>) {
    let buf = frame.buffer_mut();
    for row in 0..inner.height {
        for col in 0..inner.width {
            if !selection.contains(row, col) {
                continue;
            }
            if let Some(cell) = buf.cell_mut((inner.x + col, inner.y + row)) {
                let style = cell.style();
                cell.set_style(if style.add_modifier.contains(Modifier::REVERSED) {
                    style.remove_modifier(Modifier::REVERSED)
                } else {
                    style.add_modifier(Modifier::REVERSED)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::path::PathBuf;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, SessionId, SplitDir, pane_rects};

    use super::super::app::{model_rect, panes_area, view_rect};
    use super::super::watching::questions_in;
    use super::*;

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn screen_text(app: &App) -> String {
        screen_of(app, (100, 24))
    }

    fn screen_of(app: &App, (cols, rows): (u16, u16)) -> String {
        let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// As the service says it of a browser that came five minutes ago.
    fn connected(labels: &[&str]) -> crate::ipc::RemoteStatus {
        let since_ms = crate::output::now_ms() - 5 * 60_000;
        let connected = labels
            .iter()
            .enumerate()
            .map(|(i, label)| crate::ipc::RemoteConnected {
                browser_id: format!("rbr_{i}112131415161718191a1b1c"),
                label: (*label).into(),
                since_ms,
            });
        crate::ipc::RemoteStatus {
            on: true,
            connected: connected.collect(),
            ..Default::default()
        }
    }

    #[test]
    fn ac_10_the_marker_is_drawn_while_a_browser_is_connected() {
        for (language, says, time, cut) in [
            (
                "en",
                "● Browser connected",
                "for 5 min",
                "[ Cut off: Ctrl+B k ]",
            ),
            ("tr", "● Tarayıcı bağlı", "5 dakikadır", "[ Kes: Ctrl+B k ]"),
        ] {
            for cols in [80, 120] {
                let mut app = one_session_app();
                app.speak(Messages::for_language(language));
                let row = |app: &App| {
                    let screen = screen_of(app, (cols, 24));
                    screen.lines().nth(22).unwrap().to_owned()
                };
                assert!(!row(&app).contains(says));
                let _ = app.browsers_told(Some(connected(&["Chrome · Android"])));
                let shown = row(&app);
                for part in [says, "Chrome · Android", time, cut] {
                    assert!(shown.contains(part), "{part}: {shown}");
                }
                assert!(shown.trim_end().ends_with(cut), "{shown}");
                // Gone with the browser.
                let _ = app.browsers_told(Some(connected(&[])));
                assert!(!row(&app).contains(says));
            }
        }
    }

    fn one_session_app() -> App {
        let mut app = App::new(
            PathBuf::from("C:/proje/ön-yüz"),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.add_session(sid('a'), "api".into(), 70, 20);
        app
    }

    #[test]
    fn empty_workspace_shows_start_hint() {
        let mut layout = Layout::new(None);
        let only = layout.active().unwrap().focus;
        layout.close(only);
        let app = App::new(PathBuf::from("C:/proje"), layout, Vec::new());
        assert!(
            screen_text(&app).contains("1  Shell"),
            "{}",
            screen_text(&app)
        );
    }

    #[test]
    fn pane_shows_session_screen_text_and_alias() {
        let mut app = one_session_app();
        app.on_output(&sid('a'), "merhaba dünya".as_bytes());
        let text = screen_text(&app);
        assert!(
            text.contains("merhaba dünya") && text.contains("api"),
            "{text}"
        );
    }

    #[test]
    fn exited_session_pane_shows_exit_code() {
        let mut app = one_session_app();
        app.on_ended(&sid('a'), Some(3));
        assert!(
            screen_text(&app).contains("Ended, exit code 3"),
            "{}",
            screen_text(&app)
        );
    }

    #[test]
    fn restored_empty_pane_says_session_not_running() {
        let app = App::new(PathBuf::from("C:/proje"), Layout::new(None), Vec::new());
        assert!(
            screen_text(&app).contains("No program runs here."),
            "{}",
            screen_text(&app)
        );
    }

    #[test]
    fn status_bar_shows_workspace_and_session_count() {
        let mut app = one_session_app();
        app.layout
            .split(app.focused_pane().unwrap(), SplitDir::Stacked)
            .unwrap();
        let text = screen_text(&app);
        let status = text.lines().last().unwrap();
        assert!(
            status.contains("ön-yüz")
                && status.contains("1 running")
                && status.contains("F1 [Commands]  Ctrl+B then  ? [Keys]  d [Leave]"),
            "{status}"
        );
    }

    #[test]
    fn status_bar_says_when_teammates_questions_wait() {
        let mut app = one_session_app();
        let asked = |id: &str| serde_json::json!({"request_id": id, "status": "delivered"});
        let now = std::time::Instant::now();
        app.questions.update(
            &questions_in(&serde_json::json!([asked("r1"), asked("r2")])),
            now,
        );
        let text = screen_text(&app);
        let status = text.lines().last().unwrap();
        assert!(
            status.contains("2 questions wait") && status.contains("Ctrl+B q"),
            "{status}"
        );
        app.questions.update(&[], now);
        let text = screen_text(&app);
        assert!(!text.lines().last().unwrap().contains("Ctrl+B q"));
    }

    #[test]
    fn daemon_restarted_banner_lists_lost_sessions() {
        let app = App::new(
            PathBuf::from("C:/proje"),
            Layout::new(None),
            vec!["api".into(), "web".into()],
        );
        assert!(
            screen_text(&app).contains("Lost terminals: api, web"),
            "{}",
            screen_text(&app)
        );
    }

    #[test]
    fn terminate_confirmation_is_shown_over_the_panes() {
        let mut app = one_session_app();
        app.on_keys(b"\x02X", WHOLE);
        let text = screen_text(&app);
        assert!(text.contains("End the program in api?"), "{text}");
        assert!(text.contains("Keep it running"), "{text}");
    }

    // --- mouse (session-3) ---

    use super::super::app::Notice;
    use super::super::hits::{pane_buttons, status_button_rects};
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};

    const WHOLE: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 24,
    };

    fn buffer(app: &App) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn text_at(buf: &ratatui::buffer::Buffer, r: Rect) -> String {
        (r.x..r.x + r.width)
            .map(|x| buf[(x, r.y)].symbol())
            .collect()
    }

    #[test]
    fn a_theme_colours_the_frame_and_leaves_session_text_alone() {
        let mut app = one_session_app();
        app.on_output(&sid('a'), b"\x1b[31mkirmizi");
        let area = pane_rects(
            app.layout.active().unwrap(),
            model_rect(panes_area(WHOLE, false)),
        )[0]
        .1;
        let frame = view_rect(area);
        let colours = |app: &App| {
            let buf = buffer(app);
            let inside = &buf[(frame.x + 1, frame.y + 1)];
            assert_eq!(inside.symbol(), "k");
            (buf[(frame.x, frame.y + 1)].fg, inside.fg, inside.bg)
        };
        let before = colours(&app);
        app.theme = crate::tui::theme::Theme::named("night");
        let after = colours(&app);
        assert_ne!(before.0, after.0, "the focused border follows the theme");
        assert_eq!((before.1, before.2), (after.1, after.2));
    }

    #[test]
    fn what_a_program_draws_looks_the_same_in_every_theme() {
        let mut app = one_session_app();
        app.fit_sessions(WHOLE);
        app.on_output(&sid('a'), b"plain \x1b[1;33;44mcoloured\x1b[0m\r\n\r\nx");
        let panes = view_rect(
            pane_rects(
                app.layout.active().unwrap(),
                model_rect(panes_area(WHOLE, false)),
            )[0]
            .1,
        );
        let inside = |app: &App| {
            let buf = buffer(app);
            let rows = panes.y + 1..panes.y + panes.height - 1;
            let cells =
                rows.flat_map(|y| (panes.x + 1..panes.x + panes.width - 1).map(move |x| (x, y)));
            cells.map(|at| buf[at].clone()).collect::<Vec<_>>()
        };
        let first = inside(&app);
        for theme in crate::tui::theme::THEMES {
            app.theme = theme;
            assert!(inside(&app) == first, "{}", theme.id);
            assert_eq!(buffer(&app)[(1, 5)].bg, theme.base, "beside it: ours");
        }
    }

    #[test]
    fn few_colours_are_drawn_without_changing_what_was_chosen() {
        let mut app = one_session_app();
        app.settings.theme = Some("night".into());
        app.colours = Colours::Few;
        app.colour();
        assert_eq!(app.theme.id, "terminal");
        let chosen = super::super::overlay::Action::SetTheme("light");
        app.act(chosen, WHOLE, &mut Vec::new());
        assert_eq!(app.theme.id, "terminal");
        assert_eq!(app.settings.theme.as_deref(), Some("light"));
        app.colours = Colours::Full;
        app.colour();
        assert_eq!(app.theme.id, "light");
    }

    #[test]
    fn buttons_are_drawn_where_clicks_find_them() {
        let app = one_session_app();
        let buf = buffer(&app);
        let pane = app.focused_pane().unwrap();
        let rect = view_rect(
            pane_rects(
                app.layout.active().unwrap(),
                model_rect(panes_area(WHOLE, false)),
            )[0]
            .1,
        );
        let buttons = pane_buttons(rect, pane, &app.labels);
        let drawn: Vec<String> = buttons.iter().map(|(r, _)| text_at(&buf, *r)).collect();
        assert_eq!(drawn, vec!["[≡]", "[x]"]);
        let status: Vec<String> = status_button_rects(WHOLE, &app.labels)
            .iter()
            .map(|(r, _)| text_at(&buf, *r))
            .collect();
        assert_eq!(status, vec!["[Commands]", "[Keys]", "[Leave]"]);
    }

    #[test]
    fn workspaces_are_on_the_left_and_tabs_above_the_panes() {
        let mut app = one_session_app();
        app.set_workspaces(vec![super::super::app::Workspace {
            path: "C:/proje/sunucu".into(),
            title: None,
            running: 3,
        }]);
        let text = screen_text(&app);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains(" 1 api ") && lines[0].contains("[+ New]"));
        assert!(lines[0].starts_with("≡ Weavr "), "no box around it: {text}");
        let left = |i: usize| lines[i].chars().take(22).collect::<String>();
        let find = |name: &str| (0..24).map(left).find(|l| l.contains(name)).unwrap();
        assert!(find("ön-yüz").contains("►") && find("ön-yüz").contains(" 1"));
        assert!(!find("sunucu").contains("►") && find("sunucu").contains(" 3"));
        assert!(!find("[+ Workspace]").is_empty());
    }

    #[test]
    fn an_agents_stage_is_in_its_panes_title_and_on_its_workspace() {
        use crate::tui::watch::Sample;
        use weavr_types::Stage;
        let mut app = one_session_app();
        let key = weavr_types::workspace_key(&app.workspace);
        let mut at = |stage| {
            app.agents.observe(vec![Sample {
                session: sid('a').to_string(),
                workspace: key.clone(),
                stage: Some(stage),
                ..Sample::default()
            }]);
            let text = screen_text(&app);
            let row = text.lines().find(|l| l.contains("ön-yüz")).unwrap();
            let side: String = row.chars().take(22).collect();
            (text, side)
        };
        let (text, side) = at(Stage::Thinking);
        assert!(text.contains(" api · thinking "), "{text}");
        assert!(side.contains("… 1"), "{side}");
        at(Stage::Idle);
        let (text, side) = at(Stage::Idle);
        assert!(text.contains(" api · finished "), "{text}");
        assert!(side.contains("✓ 1"), "{side}");
        // Typing into the session means its owner has seen it.
        app.on_keys(b"x", WHOLE);
        let text = screen_text(&app);
        assert!(
            text.contains(" api ") && !text.contains("finished"),
            "{text}"
        );
    }

    #[test]
    fn a_shared_session_is_marked_and_its_menu_ends_the_sharing() {
        let mut app = one_session_app();
        assert!(!screen_text(&app).contains('●'));
        let key = weavr_types::workspace_key(&app.workspace);
        let grant = serde_json::from_value(serde_json::json!({"id": "grt_1",
            "session_alias": "api",
            "session_id": sid('a').to_string(), "grantee": "elif", "capabilities": ["ask"],
            "expires_at": "2026-12-22T15:00:00Z"}))
        .unwrap();
        app.shares = super::super::shares::Shares::new(
            &[grant],
            &[(sid('a').to_string(), key)],
            "2026-12-22T14:00:00Z",
        );
        let text = screen_text(&app);
        assert!(text.contains(" api ● "), "a mark, no words: {text}");
        let row = text.lines().find(|l| l.contains("ön-yüz")).unwrap();
        assert!(row.contains("● 1"), "the workspace too: {row}");
        app.on_keys(b"\x02m", WHOLE);
        let Some(super::super::overlay::Overlay::Panel(menu)) = &app.overlay else {
            panic!("no menu")
        };
        let stop = super::super::overlay::Action::StopSharing {
            grant: "grt_1".into(),
            about: "api (@elif)".into(),
        };
        let item = menu.items.iter().find(|i| i.action == stop).unwrap();
        assert!(item.label.contains("@elif"), "{}", item.label);
    }

    #[test]
    fn the_question_card_is_drawn_where_clicks_find_its_buttons() {
        let mut app = one_session_app();
        let question = serde_json::json!([{"request_id": "r1", "status": "delivered",
            "from": "elif", "from_device": "elif-pc", "alias": "api", "question": "Hazır mı?"}]);
        app.questions
            .update(&questions_in(&question), std::time::Instant::now());
        let buf = buffer(&app);
        let card = app.card(WHOLE).unwrap();
        assert_eq!(card.buttons.len(), 3);
        for (rect, label, _) in card.buttons {
            assert_eq!(text_at(&buf, rect), label);
        }
        assert!(screen_text(&app).contains("Hazır mı?"));
    }

    #[test]
    fn a_menu_is_drawn_where_clicks_find_its_items() {
        let mut app = one_session_app();
        app.on_keys(b"\x02m", WHOLE);
        let buf = buffer(&app);
        let Some(super::super::overlay::Overlay::Panel(panel)) = &app.overlay else {
            panic!("no menu")
        };
        for (rect, index) in panel.rects(WHOLE).items {
            assert!(text_at(&buf, rect).contains(&panel.items[index].label));
        }
    }

    #[test]
    fn selection_is_highlighted_inside_its_pane_only() {
        let mut app = one_session_app();
        app.fit_sessions(WHOLE);
        app.on_output(&sid('a'), b"secilecek metin");
        let at = |kind, col, row| MouseEvent {
            kind,
            col,
            row,
            mods: 0,
        };
        app.on_mouse(at(MouseKind::Press(MouseButton::Left), 23, 2), WHOLE);
        app.on_mouse(at(MouseKind::Release(MouseButton::Left), 30, 2), WHOLE);
        let buf = buffer(&app);
        let reversed = |x: u16, y: u16| buf[(x, y)].modifier.contains(Modifier::REVERSED);
        assert!(
            (23..=30).all(|x| reversed(x, 2)),
            "the selected cells are highlighted"
        );
        assert!(
            !reversed(31, 2) && !reversed(10, 2),
            "nothing outside the selection is"
        );
        assert!(matches!(app.notice, Some(Notice::Copied(8))));
        assert!(
            screen_text(&app)
                .lines()
                .last()
                .unwrap()
                .contains("Copied 8 characters.")
        );
    }

    #[test]
    fn a_scrolled_pane_says_it_shows_history() {
        let mut app = one_session_app();
        app.fit_sessions(WHOLE);
        let lines: String = (0..60).map(|i| format!("satir {i}\r\n")).collect();
        app.on_output(&sid('a'), lines.as_bytes());
        app.on_mouse(
            MouseEvent {
                kind: MouseKind::WheelUp,
                col: 40,
                row: 10,
                mods: 0,
            },
            WHOLE,
        );
        let text = screen_text(&app);
        assert!(text.contains("history: 3 lines up"), "{text}");
        assert!(
            text.contains("satir 38"),
            "the pane shows older lines:\n{text}"
        );
    }

    #[test]
    fn status_bar_says_when_ctrl_b_waits_for_a_command() {
        let mut app = one_session_app();
        app.on_keys(b"\x02", WHOLE);
        let text = screen_text(&app);
        assert!(
            text.lines()
                .last()
                .unwrap()
                .starts_with(" Ctrl+B: now a key"),
            "{text}"
        );
    }

    #[test]
    fn a_panes_title_says_as_much_as_fits() {
        use crate::tui::watch::Sample;
        use weavr_types::Stage;
        let mut app = one_session_app();
        app.agents.observe(vec![Sample {
            session: sid('a').to_string(),
            agent: "OpenCode".into(),
            stage: Some(Stage::Waiting),
            ..Sample::default()
        }]);
        app.descriptions.insert(sid('a'), "Ödeme iadeleri".into());
        let session = &app.sessions[&sid('a')];
        let title = |room| pane_title(&app, (&sid('a'), session), room, false, false);
        assert_eq!(
            title(60),
            " api · waiting for you · OpenCode — Ödeme iadeleri "
        );
        assert_eq!(title(36), " api · waiting for you · OpenCode ");
        assert_eq!(title(30), " api · waiting for you ");
        assert_eq!(title(12), " api ");
        for room in 0..60 {
            assert!(hits::width(&title(room)) <= room.max(1), "{room}");
        }
    }

    #[test]
    fn background_sessions_are_listed_in_the_sidebar() {
        let mut app = one_session_app();
        let pane = app.focused_pane().unwrap();
        let other = app.layout.split(pane, SplitDir::SideBySide).unwrap();
        app.layout.tabs[0].focus = pane;
        app.on_keys(b"\x02x", WHOLE);
        assert_eq!(app.focused_pane(), Some(other));
        let text = screen_text(&app);
        let sidebar: Vec<String> = text.lines().map(|l| l.chars().take(21).collect()).collect();
        assert_eq!(
            sidebar[2], "  · api             -",
            "no tab shows it: {text}"
        );
    }
}
