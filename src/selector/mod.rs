use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Paragraph, Wrap,
    },
};

use crate::{
    SessionRow, filter_sessions,
    indexer::search::{ContentScope, QueryError, SearchIndex, is_corruption},
    session_date, terminal,
    ui::{bottom_scroll_offset, fit_width, fit_width_tail, half_page_height, pane_content_area},
    ui_state::ExecVisibility,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Search,
    ColumnSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneFocus {
    Sessions,
    Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchTarget {
    Metadata,
    Content(ContentScope),
}
impl SearchTarget {
    fn next(self) -> Self {
        match self {
            Self::Metadata => Self::Content(ContentScope::All),
            Self::Content(ContentScope::All) => Self::Content(ContentScope::User),
            Self::Content(ContentScope::User) => Self::Content(ContentScope::Agent),
            Self::Content(ContentScope::Agent) => Self::Content(ContentScope::Exec),
            Self::Content(ContentScope::Exec) => Self::Metadata,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Content(ContentScope::All) => "content:all",
            Self::Content(ContentScope::User) => "content:user",
            Self::Content(ContentScope::Agent) => "content:agent",
            Self::Content(ContentScope::Exec) => "content:exec",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SelectorAction {
    Quit,
    OpenReplay(PathBuf),
}

pub(crate) struct SelectorApp {
    search_index: SearchIndex,
    all_rows: Vec<SessionRow>,
    total_rows: usize,
    show_subsession_badges: bool,
    filtered: Vec<SessionRow>,
    list_state: ListState,
    query: String,
    search_target: SearchTarget,
    mode: Mode,
    focus: PaneFocus,
    metadata_scroll: usize,
    message_scroll: u16,
    sessions_page_height: u16,
    sessions_view_width: u16,
    message_page_height: u16,
    message_max_scroll: u16,
    show_help: bool,
    exec_visibility: ExecVisibility,
    status: Option<String>,
    modified: std::collections::HashMap<PathBuf, String>,
    header: bool,
    column: usize,
    filters: [String; 5],
    sort: Option<(usize, bool)>,
    saved_query: String,
    saved_target: SearchTarget,
    show_details: bool,
    details_scroll: u16,
    details_height: u16,
    details_max: u16,
}

impl SelectorApp {
    pub(crate) fn new(search_index: SearchIndex, exec_visibility: ExecVisibility) -> Result<Self> {
        let modified = search_index.modified_times()?;
        let mut filtered = search_index.all_sessions()?;
        filtered.sort_by(|a, b| {
            modified
                .get(&b.path)
                .cmp(&modified.get(&a.path))
                .then_with(|| a.path.cmp(&b.path))
        });
        let total_rows = filtered.len();
        let show_subsession_badges = search_index.includes_subsessions();
        let mut list_state = ListState::default();
        if !filtered.is_empty() {
            list_state.select(Some(0));
        }

        Ok(Self {
            search_index,
            all_rows: filtered.clone(),
            total_rows,
            show_subsession_badges,
            filtered,
            list_state,
            query: String::new(),
            search_target: SearchTarget::Metadata,
            mode: Mode::Normal,
            focus: PaneFocus::Sessions,
            metadata_scroll: 0,
            message_scroll: 0,
            sessions_page_height: 1,
            sessions_view_width: 0,
            message_page_height: 1,
            message_max_scroll: 0,
            show_help: false,
            exec_visibility,
            status: None,
            modified,
            header: false,
            column: 0,
            filters: Default::default(),
            sort: None,
            saved_query: String::new(),
            saved_target: SearchTarget::Metadata,
            show_details: false,
            details_scroll: 0,
            details_height: 1,
            details_max: 0,
        })
    }

    fn selected_index(&self) -> Option<usize> {
        self.list_state.selected()
    }

    fn selected_row(&self) -> Option<&SessionRow> {
        self.selected_index()
            .and_then(|index| self.filtered.get(index))
    }

    fn selected_path(&self) -> Option<PathBuf> {
        self.selected_row().map(|row| row.path.clone())
    }

    fn selected_resume_command(&self) -> Option<String> {
        self.selected_row().and_then(resume_command)
    }

    fn refresh_filter(&mut self) {
        let result = match self.search_target {
            SearchTarget::Metadata => Ok(filter_sessions(&self.all_rows, &self.query)),
            SearchTarget::Content(scope) => self
                .search_index
                .search_content(&self.query, scope)
                .map(|hits| hits.into_iter().map(|hit| hit.row).collect()),
        };
        match result {
            Ok(rows) => {
                self.filtered = rows;
                self.apply_columns();
                self.list_state
                    .select((!self.filtered.is_empty()).then_some(0));
                self.message_scroll = 0;
                self.status = None;
            }
            Err(error) => {
                self.status = Some(format_search_error(&error));
            }
        }
    }

    fn column_value<'a>(&'a self, row: &'a SessionRow, column: usize) -> &'a str {
        match column {
            0 => self
                .modified
                .get(&row.path)
                .map(String::as_str)
                .unwrap_or(""),
            1 => row.cwd.as_deref().unwrap_or(""),
            2 => row.branch.as_deref().unwrap_or(""),
            3 => row.repository_url.as_deref().unwrap_or(""),
            _ => &row.first_message,
        }
    }

    fn apply_columns(&mut self) {
        let mut rows = std::mem::take(&mut self.filtered);
        rows.retain(|row| {
            (1..5).all(|i| {
                self.filters[i].split_whitespace().all(|term| {
                    self.column_value(row, i)
                        .to_lowercase()
                        .contains(&term.to_lowercase())
                })
            })
        });
        if let Some((column, descending)) = self.sort {
            rows.sort_by(|a, b| {
                let left = self.column_value(a, column).to_lowercase();
                let right = self.column_value(b, column).to_lowercase();
                let ordering = match (left.is_empty(), right.is_empty()) {
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ if descending => right.cmp(&left),
                    _ => left.cmp(&right),
                };
                ordering.then_with(|| a.path.cmp(&b.path))
            });
        }
        self.filtered = rows;
    }

    fn ensure_column_visible(&mut self) {
        if self.column == 0 {
            self.metadata_scroll = 0;
            return;
        }
        let widths = [20, 24, 18, 28];
        let start = usize::from(self.show_subsession_badges) * 7
            + widths[..self.column.min(4)]
                .iter()
                .map(|width| width + 3)
                .sum::<usize>();
        let width = widths
            .get(self.column)
            .copied()
            .unwrap_or("First message".len() + 2);
        let view = usize::from(self.sessions_view_width);
        if start < self.metadata_scroll {
            self.metadata_scroll = start;
        } else if view > 0 && start + width > self.metadata_scroll + view {
            self.metadata_scroll = (start + width).saturating_sub(view);
        }
    }

    fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            PaneFocus::Sessions => PaneFocus::Message,
            PaneFocus::Message => PaneFocus::Sessions,
        };
    }

    fn next_search_target(&mut self) {
        self.search_target = self.search_target.next();
        self.refresh_filter();
    }

    fn metadata_scroll_right(&mut self) {
        self.metadata_scroll = self.metadata_scroll.saturating_add(4);
    }

    fn metadata_scroll_left(&mut self) {
        self.metadata_scroll = self.metadata_scroll.saturating_sub(4);
    }

    fn metadata_scroll_home(&mut self) {
        self.metadata_scroll = 0;
    }

    fn message_line_down(&mut self) {
        self.message_scroll = self
            .message_scroll
            .saturating_add(1)
            .min(self.message_max_scroll);
    }

    fn message_line_up(&mut self) {
        self.message_scroll = self.message_scroll.saturating_sub(1);
    }

    fn message_page_down(&mut self) {
        self.message_scroll = self
            .message_scroll
            .saturating_add(half_page_height(self.message_page_height))
            .min(self.message_max_scroll);
    }

    fn message_page_up(&mut self) {
        self.message_scroll = self
            .message_scroll
            .saturating_sub(half_page_height(self.message_page_height));
    }

    fn copy_resume_command_to_clipboard(&mut self) {
        let Some(command) = self.selected_resume_command() else {
            self.status = Some("selected session has no id".to_string());
            return;
        };

        match arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.set_text(command.clone()))
        {
            Ok(()) => {
                self.status = Some(format!("copied: {command}"));
            }
            Err(err) => {
                self.status = Some(format!("clipboard copy failed: {err}"));
            }
        }
    }

    pub(crate) fn exec_visibility(&self) -> ExecVisibility {
        self.exec_visibility
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.filtered.is_empty()
    }

    pub(crate) fn set_exec_visibility(&mut self, visibility: ExecVisibility) {
        self.exec_visibility = visibility;
    }

    fn toggle_exec_visibility(&mut self) {
        self.exec_visibility.toggle();
        self.status = None;
    }

    fn move_next(&mut self) {
        if self.filtered.is_empty() {
            return;
        }
        let next = match self.selected_index() {
            Some(index) if index + 1 < self.filtered.len() => index + 1,
            _ => 0,
        };
        self.list_state.select(Some(next));
        self.message_scroll = 0;
    }

    fn move_previous(&mut self) {
        if self.filtered.is_empty() {
            return;
        }
        let previous = match self.selected_index() {
            Some(0) | None => self.filtered.len() - 1,
            Some(index) => index - 1,
        };
        self.list_state.select(Some(previous));
        self.message_scroll = 0;
    }

    fn move_first(&mut self) {
        if !self.filtered.is_empty() {
            self.list_state.select(Some(0));
            self.message_scroll = 0;
        }
    }

    fn move_last(&mut self) {
        if !self.filtered.is_empty() {
            self.list_state.select(Some(self.filtered.len() - 1));
            self.message_scroll = 0;
        }
    }

    fn page_down(&mut self, amount: usize) {
        for _ in 0..amount.max(1) {
            self.move_next();
        }
    }

    fn page_up(&mut self, amount: usize) {
        for _ in 0..amount.max(1) {
            self.move_previous();
        }
    }

    pub(crate) fn clear_status(&mut self) {
        self.status = None;
    }

    pub(crate) fn set_status(&mut self, status: impl Into<String>) {
        self.status = Some(status.into());
    }

    fn handle_key(&mut self, key: KeyEvent) -> Option<SelectorAction> {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(SelectorAction::Quit);
        }

        if self.show_details {
            match key.code {
                KeyCode::Esc | KeyCode::Char('i') | KeyCode::Char('q') => self.show_details = false,
                KeyCode::Char('e') => self.toggle_exec_visibility(),
                KeyCode::Char('j') | KeyCode::Down => {
                    self.details_scroll =
                        self.details_scroll.saturating_add(1).min(self.details_max)
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.details_scroll = self.details_scroll.saturating_sub(1)
                }
                KeyCode::Char('d') | KeyCode::PageDown => {
                    self.details_scroll = self
                        .details_scroll
                        .saturating_add(half_page_height(self.details_height))
                        .min(self.details_max)
                }
                KeyCode::Char('u') | KeyCode::PageUp => {
                    self.details_scroll = self
                        .details_scroll
                        .saturating_sub(half_page_height(self.details_height))
                }
                KeyCode::Char('g') | KeyCode::Home => self.details_scroll = 0,
                KeyCode::Char('G') | KeyCode::End => self.details_scroll = self.details_max,
                _ => {}
            }
            return None;
        }
        if self.show_help {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') => self.show_help = false,
                KeyCode::Char('q') => return Some(SelectorAction::Quit),
                _ => {}
            }
            return None;
        }

        if self.mode == Mode::Normal && self.header {
            match key.code {
                KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('j') | KeyCode::Down => {
                    self.header = false
                }
                KeyCode::Char('q') => return Some(SelectorAction::Quit),
                KeyCode::Char('?') => self.show_help = true,
                KeyCode::Tab => {
                    self.header = false;
                    self.toggle_focus();
                }
                KeyCode::Char('1'..='5') => {
                    if let KeyCode::Char(c) = key.code {
                        self.column = c as usize - '1' as usize;
                    }
                }
                KeyCode::Left | KeyCode::Char('h') => self.column = self.column.saturating_sub(1),
                KeyCode::Right | KeyCode::Char('l') => self.column = (self.column + 1).min(4),
                KeyCode::Enter => {
                    let selected = self.selected_path();
                    self.sort = match self.sort {
                        Some((c, true)) if c == self.column => Some((c, false)),
                        Some((c, false)) if c == self.column => None,
                        _ => Some((self.column, true)),
                    };
                    self.refresh_filter();
                    if let Some(path) = selected {
                        if let Some(index) = self.filtered.iter().position(|row| row.path == path) {
                            self.list_state.select(Some(index));
                        }
                    }
                }
                KeyCode::Char('/') if self.column > 0 => {
                    self.saved_query = self.filters[self.column].clone();
                    self.mode = Mode::ColumnSearch;
                }
                KeyCode::Char('/') => {
                    self.status = Some("modified is not searchable; Enter sorts it".into())
                }
                KeyCode::Char('c') => {
                    self.filters = Default::default();
                    self.sort = None;
                    self.refresh_filter();
                }
                _ => {}
            }
            self.ensure_column_visible();
            return None;
        }
        match self.mode {
            Mode::Normal => match key.code {
                KeyCode::Char('q') => Some(SelectorAction::Quit),
                KeyCode::Esc => {
                    if !self.query.is_empty() {
                        self.query.clear();
                        self.refresh_filter();
                        None
                    } else if self.filters.iter().any(|x| !x.is_empty()) {
                        self.filters = Default::default();
                        self.refresh_filter();
                        None
                    } else if self.sort.is_some() {
                        let selected = self.selected_path();
                        self.sort = None;
                        self.refresh_filter();
                        if let Some(path) = selected {
                            if let Some(i) = self.filtered.iter().position(|r| r.path == path) {
                                self.list_state.select(Some(i));
                            }
                        }
                        None
                    } else {
                        Some(SelectorAction::Quit)
                    }
                }
                KeyCode::Char('s') => {
                    self.focus = PaneFocus::Sessions;
                    self.header = true;
                    self.ensure_column_visible();
                    None
                }
                KeyCode::Char('c') => {
                    self.filters = Default::default();
                    self.sort = None;
                    self.refresh_filter();
                    None
                }
                KeyCode::Char('i') if self.selected_row().is_some() => {
                    self.details_scroll = 0;
                    self.show_details = true;
                    None
                }
                KeyCode::Enter => self.selected_path().map(SelectorAction::OpenReplay),
                KeyCode::Char('e') if key.modifiers.is_empty() => {
                    self.toggle_exec_visibility();
                    None
                }
                KeyCode::Char('/') => {
                    self.saved_query = self.query.clone();
                    self.saved_target = self.search_target;
                    self.mode = Mode::Search;
                    None
                }
                KeyCode::Char('?') => {
                    self.show_help = true;
                    None
                }
                KeyCode::Char('y') => {
                    self.copy_resume_command_to_clipboard();
                    None
                }
                KeyCode::Tab => {
                    self.toggle_focus();
                    None
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    match self.focus {
                        PaneFocus::Sessions => self.move_next(),
                        PaneFocus::Message => self.message_line_down(),
                    }
                    None
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    match self.focus {
                        PaneFocus::Sessions => self.move_previous(),
                        PaneFocus::Message => self.message_line_up(),
                    }
                    None
                }
                KeyCode::Char('d') | KeyCode::PageDown => {
                    match self.focus {
                        PaneFocus::Sessions => {
                            self.page_down(usize::from(half_page_height(self.sessions_page_height)))
                        }
                        PaneFocus::Message => self.message_page_down(),
                    }
                    None
                }
                KeyCode::Char('u') | KeyCode::PageUp => {
                    match self.focus {
                        PaneFocus::Sessions => {
                            self.page_up(usize::from(half_page_height(self.sessions_page_height)))
                        }
                        PaneFocus::Message => self.message_page_up(),
                    }
                    None
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    match self.focus {
                        PaneFocus::Sessions => self.move_first(),
                        PaneFocus::Message => self.message_scroll = 0,
                    }
                    None
                }
                KeyCode::Char('G') | KeyCode::End => {
                    match self.focus {
                        PaneFocus::Sessions => self.move_last(),
                        PaneFocus::Message => self.message_scroll = self.message_max_scroll,
                    }
                    None
                }
                KeyCode::Char('h') | KeyCode::Left => {
                    self.metadata_scroll_left();
                    None
                }
                KeyCode::Char('l') | KeyCode::Right => {
                    self.metadata_scroll_right();
                    None
                }
                KeyCode::Char('0') => {
                    self.metadata_scroll_home();
                    None
                }
                _ => None,
            },
            Mode::Search => {
                match key.code {
                    KeyCode::Esc => {
                        self.query = self.saved_query.clone();
                        self.search_target = self.saved_target;
                        self.refresh_filter();
                        self.mode = Mode::Normal;
                    }
                    KeyCode::Enter => self.mode = Mode::Normal,
                    KeyCode::Tab => self.next_search_target(),
                    KeyCode::Backspace => {
                        self.query.pop();
                        self.refresh_filter();
                    }
                    KeyCode::Char(ch) => {
                        self.query.push(ch);
                        self.refresh_filter();
                    }
                    _ => {}
                }
                None
            }
            Mode::ColumnSearch => {
                match key.code {
                    KeyCode::Esc => {
                        self.filters[self.column] = self.saved_query.clone();
                        self.refresh_filter();
                        self.mode = Mode::Normal;
                    }
                    KeyCode::Enter => self.mode = Mode::Normal,
                    KeyCode::Backspace => {
                        self.filters[self.column].pop();
                        self.refresh_filter();
                    }
                    KeyCode::Char(ch) => {
                        self.filters[self.column].push(ch);
                        self.refresh_filter();
                    }
                    _ => {}
                }
                None
            }
        }
    }
}

pub(crate) fn run(app: &mut SelectorApp) -> Result<SelectorAction> {
    terminal::with_terminal(|terminal| run_event_loop(terminal, app))
}

fn run_event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut SelectorApp,
) -> Result<SelectorAction> {
    loop {
        terminal.draw(|frame| render(frame, app))?;

        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }

            if let Some(action) = app.handle_key(key) {
                return Ok(action);
            }
        }
    }
}

fn render(frame: &mut Frame, app: &mut SelectorApp) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(frame.area());

    render_header(frame, root[0], app);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(root[1]);

    render_list(frame, body[0], app);
    render_message(frame, body[1], app);
    render_footer(frame, root[2], app);

    if app.show_help {
        render_help(frame);
    } else if app.show_details {
        render_details(frame, app);
    }
}

fn render_header(frame: &mut Frame, area: Rect, app: &SelectorApp) {
    let selected = app
        .selected_index()
        .map(|index| format!("{}/{}", index + 1, app.filtered.len()))
        .unwrap_or_else(|| "0/0".to_string());

    let query = if app.query.is_empty() {
        String::new()
    } else {
        format!(" | /{}", app.query)
    };

    let names = ["modified", "path", "branch", "repository", "first message"];
    let mut summary = String::new();
    if let Some((i, desc)) = app.sort {
        summary.push_str(&format!(
            " | sort: {}{}",
            names[i],
            if desc { "▼" } else { "▲" }
        ));
    }
    let filters = app
        .filters
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_empty())
        .map(|(i, f)| format!("{}~{}", names[i], f))
        .collect::<Vec<_>>();
    if !filters.is_empty() {
        summary.push_str(&format!(" | filter: {}", filters.join(" ")));
    }
    let header = Line::from(vec![
        Span::styled(
            " Codex Sessions ",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(selected, Style::default().fg(Color::Cyan)),
        Span::raw(format!(
            " of {}{query} | exec: {}",
            app.total_rows,
            app.exec_visibility.label()
        )),
        Span::styled(summary, Style::default().fg(Color::Yellow)),
    ]);

    frame.render_widget(header, area);
}

fn render_list(frame: &mut Frame, area: Rect, app: &mut SelectorApp) {
    let content = pane_content_area(area);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(content);
    app.sessions_page_height = parts[1].height.max(1);
    app.sessions_view_width = parts[1].width.saturating_sub(2);
    if app.header {
        app.ensure_column_visible();
    }
    let names = ["Modified", "Path", "Branch", "Repository", "First message"];
    let colors = [
        Color::Cyan,
        Color::Green,
        Color::Yellow,
        Color::Magenta,
        Color::White,
    ];
    let mut segments = Vec::new();
    if app.show_subsession_badges {
        segments.push((" ".repeat(7), Style::default()));
    }
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            segments.push((" | ".into(), Style::default().fg(Color::DarkGray)));
        }
        let mark = match app.sort {
            Some((c, true)) if c == i => " ▼",
            Some((c, false)) if c == i => " ▲",
            _ => "",
        };
        let label = format!(
            "{name}{mark}{}",
            if app.filters[i].is_empty() { "" } else { "*" }
        );
        let label = if i < 4 {
            fit_width(&label, [20, 24, 18, 28][i])
        } else {
            label
        };
        let style = Style::default().fg(colors[i]);
        let style = if app.header && app.column == i {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        };
        segments.push((label, style));
    }
    let mut header = scrolled_segments(&segments, app.metadata_scroll);
    header.spans.insert(0, Span::raw("  "));
    frame.render_widget(
        header.style(Style::default().add_modifier(Modifier::BOLD)),
        parts[0],
    );

    let items: Vec<ListItem> = app
        .filtered
        .iter()
        .map(|row| {
            let mut segments = metadata_segments(row, app.show_subsession_badges);
            let offset = usize::from(app.show_subsession_badges);
            segments[offset].0 = app
                .modified
                .get(&row.path)
                .and_then(|s| s.get(..16))
                .map(|s| format!("{s}Z"))
                .unwrap_or_else(|| "-".into());
            for (position, width) in [
                (offset, 20),
                (offset + 2, 24),
                (offset + 4, 18),
                (offset + 6, 28),
            ] {
                segments[position].0 = if position == offset + 2 || position == offset + 4 {
                    fit_width_tail(&segments[position].0, width)
                } else {
                    fit_width(&segments[position].0, width)
                };
            }
            segments.push((" | ".into(), Style::default().fg(Color::DarkGray)));
            segments.push((
                row.first_message.lines().next().unwrap_or("").to_string(),
                Style::default(),
            ));
            ListItem::new(scrolled_segments(&segments, app.metadata_scroll))
        })
        .collect();

    let title = if app.mode != Mode::Normal {
        " Sessions [search] "
    } else if app.header {
        " Sessions [header] "
    } else if app.focus == PaneFocus::Sessions {
        " Sessions [focus] "
    } else {
        " Sessions "
    };
    let border_style = if app.mode != Mode::Normal {
        Style::default().fg(Color::Yellow)
    } else if app.focus == PaneFocus::Sessions {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    frame.render_widget(
        Block::new()
            .title(title)
            .borders(Borders::ALL)
            .border_style(border_style),
        area,
    );
    let list = List::new(items)
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ")
        .highlight_spacing(HighlightSpacing::Always);
    frame.render_stateful_widget(list, parts[1], &mut app.list_state);
}

fn render_message(frame: &mut Frame, area: Rect, app: &mut SelectorApp) {
    let content_area = pane_content_area(area);
    app.message_page_height = content_area.height.max(1);

    let Some((first_message, date)) = app
        .selected_row()
        .map(|row| (row.first_message.clone(), session_date(row)))
    else {
        app.message_max_scroll = 0;
        app.message_scroll = 0;
        let empty = Paragraph::new("No matching sessions")
            .block(Block::new().title(" First Message ").borders(Borders::ALL));
        frame.render_widget(empty, area);
        return;
    };

    app.message_max_scroll = bottom_scroll_offset(
        message_line_count(&first_message, content_area.width),
        content_area.height,
    );
    app.message_scroll = app.message_scroll.min(app.message_max_scroll);

    let title = if app.focus == PaneFocus::Message {
        format!(" First Message [focus]: {date} ")
    } else {
        format!(" First Message: {date} ")
    };
    let border_style = if app.focus == PaneFocus::Message {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    let text = message_text(&first_message);

    let paragraph = Paragraph::new(text)
        .block(
            Block::new()
                .title(title)
                .borders(Borders::ALL)
                .border_style(border_style),
        )
        .wrap(Wrap { trim: false })
        .scroll((app.message_scroll, 0));

    frame.render_widget(paragraph, area);
}

fn render_details(frame: &mut Frame, app: &mut SelectorApp) {
    let Some(row) = app.selected_row() else {
        return;
    };
    let modified = app
        .modified
        .get(&row.path)
        .and_then(|s| s.get(..16))
        .map(|s| format!("{s}Z"))
        .unwrap_or_else(|| "-".into());
    let text = format!(
        "Date: {}\n\nFile modified (UTC): {}\n\nWorking directory: {}\n\nBranch: {}\n\nRepository: {}\n\nSession ID: {}\n\nFile: {}",
        dash_empty(&session_date(row)),
        modified,
        dash_empty(row.cwd.as_deref().unwrap_or_default()),
        dash_empty(row.branch.as_deref().unwrap_or_default()),
        dash_empty(row.repository_url.as_deref().unwrap_or_default()),
        dash_empty(row.id.as_deref().unwrap_or_default()),
        row.path.display()
    );
    let area = centered_rect(80, 80, frame.area());
    let content = pane_content_area(area);
    app.details_height = content.height.max(1);
    let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
    app.details_max = bottom_scroll_offset(paragraph.line_count(content.width), content.height);
    app.details_scroll = app.details_scroll.min(app.details_max);
    let paragraph = paragraph
        .block(
            Block::new()
                .title(format!(
                    " Session details | exec: {}  e toggle  i/Esc/q close ",
                    app.exec_visibility.label()
                ))
                .borders(Borders::ALL),
        )
        .scroll((app.details_scroll, 0));
    frame.render_widget(Clear, area);
    frame.render_widget(paragraph, area);
}

fn message_line_count(message: &str, width: u16) -> usize {
    Paragraph::new(message_text(message))
        .wrap(Wrap { trim: false })
        .line_count(width)
}

fn message_text(message: &str) -> Text<'static> {
    Text::from(
        message
            .lines()
            .map(|line| Line::raw(line.to_string()))
            .collect::<Vec<_>>(),
    )
}

fn render_footer(frame: &mut Frame, area: Rect, app: &SelectorApp) {
    let status = app
        .status
        .as_deref()
        .map(|status| format!(" | {status}"))
        .unwrap_or_default();

    let footer = match app.mode {
        Mode::Normal if app.header => Line::from(" focus: header | 1-5 column  h/l move  Enter sort desc/asc/default  / filter  c clear  Esc/s/j back  q quit  ? help"),
        Mode::Normal => Line::from(vec![
            Span::raw(" focus: "),
            Span::styled(app.focus.label(), Style::default().fg(Color::Cyan)),
            Span::raw(" | "),
            Span::raw(" j/k ↑/↓ move "),
            Span::raw(" d/u half-page "),
            Span::raw(" g/G first/last "),
            Span::raw(" h/l ←/→ x-scroll "),
            Span::raw(" Tab focus "),
            Span::raw(" / search  s columns  c clear "),
            Span::raw(" Enter replay  i details "),
            Span::raw(" e exec "),
            Span::raw(" y copy-resume "),
            Span::raw(" q quit "),
            Span::raw(" Ctrl-C quit "),
            Span::raw(" ? help "),
            Span::styled(status, Style::default().fg(Color::Yellow)),
        ]),
        Mode::ColumnSearch => Line::from(format!(
            " filter: {} /{}  Enter accept (empty removes)  Esc cancel",
            ["modified", "path", "branch", "repository", "first message"][app.column], app.filters[app.column]
        )),
        Mode::Search => Line::from(vec![
            Span::raw(" search: "),
            Span::styled(app.search_target.label(), Style::default().fg(Color::Cyan)),
            Span::raw(" /"),
            Span::styled(app.query.clone(), Style::default().fg(Color::Yellow)),
            Span::raw("  Tab target  Enter accept  Esc cancel  Ctrl-C quit  Backspace delete "),
            Span::styled(status, Style::default().fg(Color::Yellow)),
        ]),
    }
    .gray();

    frame.render_widget(footer, area);
}

fn render_help(frame: &mut Frame) {
    let area = centered_rect(76, 70, frame.area());
    let help = Paragraph::new(vec![
        Line::styled(
            "Codex Session Selector",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Line::raw(""),
        Line::raw("Left pane shows date, cwd, branch, and repository URL."),
        Line::raw("Right pane shows the selected session's first user message."),
        Line::raw(""),
        Line::raw("Focus"),
        Line::raw("  Tab             switch focus between sessions/message"),
        Line::raw(""),
        Line::raw("Movement"),
        Line::raw("  j / Down        next session or scroll message down one line"),
        Line::raw("  k / Up          previous session or scroll message up one line"),
        Line::raw("  d / PageDown    move or scroll the focused pane down half a page"),
        Line::raw("  u / PageUp      move or scroll the focused pane up half a page"),
        Line::raw("  g / Home        first session or message top"),
        Line::raw("  G / End         last session or message bottom (last line visible)"),
        Line::raw("  h / Left        horizontal scroll session metadata left"),
        Line::raw("  l / Right       horizontal scroll session metadata right"),
        Line::raw("  0               reset horizontal scroll"),
        Line::raw(""),
        Line::raw("Columns: s focus header; 1-5 or h/l select; Enter sorts; / filters; c clears."),
        Line::raw("Search"),
        Line::raw("  /               interactive search"),
        Line::raw("  Tab             cycle metadata/content:all/user/agent/exec"),
        Line::raw("  Enter           accept search"),
        Line::raw("  Esc             leave search/help or quit"),
        Line::raw(""),
        Line::raw("Other"),
        Line::raw("  Enter           replay the selected jsonl path"),
        Line::raw("                  return from replay to this selector when replay exits"),
        Line::raw("  e               toggle exec entries for the next replay"),
        Line::raw("  i               show full session details"),
        Line::raw("  y               copy resume command with working directory to clipboard"),
        Line::raw("  ?               toggle help"),
        Line::raw("  q / Ctrl-C      quit"),
    ])
    .block(Block::new().title(" Help ").borders(Borders::ALL))
    .wrap(Wrap { trim: false });

    frame.render_widget(Clear, area);
    frame.render_widget(help, area);
}

fn metadata_segments(row: &SessionRow, show_subsession_badge: bool) -> Vec<(String, Style)> {
    let mut segments = Vec::new();
    if show_subsession_badge {
        let (label, style) = if row.is_subsession {
            ("[SUB] ", Style::default().fg(Color::Yellow))
        } else {
            ("[MAIN] ", Style::default().fg(Color::Cyan))
        };
        segments.push((label.to_string(), style));
    }
    segments.extend([
        (
            dash_empty(&session_date(row)).to_string(),
            Style::default().fg(Color::Cyan),
        ),
        (" | ".to_string(), Style::default().fg(Color::DarkGray)),
        (
            dash_empty(row.cwd.as_deref().unwrap_or_default()).to_string(),
            Style::default().fg(Color::Green),
        ),
        (" | ".to_string(), Style::default().fg(Color::DarkGray)),
        (
            dash_empty(row.branch.as_deref().unwrap_or_default()).to_string(),
            Style::default().fg(Color::Yellow),
        ),
        (" | ".to_string(), Style::default().fg(Color::DarkGray)),
        (
            dash_empty(row.repository_url.as_deref().unwrap_or_default()).to_string(),
            Style::default().fg(Color::Magenta),
        ),
    ]);
    segments
}

#[cfg(test)]
fn metadata_plain(row: &SessionRow, show_subsession_badge: bool) -> String {
    metadata_segments(row, show_subsession_badge)
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>()
        .join("")
}

fn scrolled_segments(segments: &[(String, Style)], scroll: usize) -> Line<'static> {
    let mut remaining = scroll;
    let mut spans = Vec::new();

    for (text, style) in segments {
        let char_count = text.chars().count();
        if remaining >= char_count {
            remaining -= char_count;
            continue;
        }

        let visible = text.chars().skip(remaining).collect::<String>();
        remaining = 0;
        if !visible.is_empty() {
            spans.push(Span::styled(visible, *style));
        }
    }

    Line::from(spans)
}

fn resume_command(row: &SessionRow) -> Option<String> {
    let id = row.id.as_deref().filter(|id| !id.trim().is_empty())?;
    let command = format!("codex resume {}", shell_quote(id));
    Some(
        match row.cwd.as_deref().filter(|cwd| !cwd.trim().is_empty()) {
            Some(cwd) => format!("cd {} && {command}", shell_quote(cwd)),
            None => command,
        },
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn dash_empty(value: &str) -> &str {
    if value.trim().is_empty() { "-" } else { value }
}

impl PaneFocus {
    fn label(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Message => "message",
        }
    }
}

fn format_search_error(error: &anyhow::Error) -> String {
    if let Some(query_error) = error.downcast_ref::<QueryError>() {
        return format!("search query error: {query_error}");
    }
    if is_corruption(error) {
        return format!("search failed: {error}; run `select-codex-session index --rebuild`");
    }
    format!("search failed: {error}; refresh or rebuild the index")
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::IndexOptions,
        indexer::{build_index, store::SessionView},
        test_support::SessionFixture,
    };
    use crossterm::event::{KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn render_at(app: &mut SelectorApp, width: u16, height: u16) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
    }

    fn sample_rows() -> Vec<SessionRow> {
        vec![
            SessionRow {
                path: PathBuf::from("/tmp/a.jsonl"),
                id: None,
                timestamp: Some("2026-05-27T01:00:00Z".to_string()),
                cwd: Some("/repo/alpha".to_string()),
                repository_url: Some("https://git.example/alpha.git".to_string()),
                branch: Some("main".to_string()),
                first_message: "Fix README parser".to_string(),
                is_subsession: false,
            },
            SessionRow {
                path: PathBuf::from("/tmp/b.jsonl"),
                id: None,
                timestamp: Some("2026-05-28T01:00:00Z".to_string()),
                cwd: Some("/repo/beta".to_string()),
                repository_url: Some("https://git.example/beta.git".to_string()),
                branch: Some("feature/search".to_string()),
                first_message: "add selector".to_string(),
                is_subsession: false,
            },
        ]
    }

    fn sample_app(visibility: ExecVisibility) -> (SessionFixture, SelectorApp) {
        let fixture = SessionFixture::new();
        fixture.write_named_session("a.jsonl", "Fix README parser", false);
        fixture.write_named_session("b.jsonl", "add selector", false);
        let db = fixture.path("index.sqlite3");
        build_index(&IndexOptions {
            output: db.clone(),
            sessions_root: fixture.sessions_root(),
            rebuild: false,
            quick_check: false,
            include_subsessions: false,
            include_empty_messages: false,
            include_exec: false,
        })
        .unwrap();
        let index = SearchIndex::open(&db, SessionView::default()).unwrap();
        let app = SelectorApp::new(index, visibility).unwrap();
        (fixture, app)
    }

    #[test]
    fn metadata_plain_uses_requested_column_order() {
        let rows = sample_rows();

        assert_eq!(
            metadata_plain(&rows[1], false),
            "2026-05-28 | /repo/beta | feature/search | https://git.example/beta.git"
        );
    }

    #[test]
    fn metadata_badges_are_shown_only_when_subsessions_are_included() {
        let mut rows = sample_rows();
        rows[1].is_subsession = true;

        assert_eq!(
            metadata_plain(&rows[0], false),
            "2026-05-27 | /repo/alpha | main | https://git.example/alpha.git"
        );
        assert_eq!(
            metadata_plain(&rows[0], true),
            "[MAIN] 2026-05-27 | /repo/alpha | main | https://git.example/alpha.git"
        );
        assert_eq!(
            metadata_plain(&rows[1], true),
            "[SUB] 2026-05-28 | /repo/beta | feature/search | https://git.example/beta.git"
        );
    }

    #[test]
    fn selector_app_shows_badges_only_for_an_include_subsessions_view() {
        let fixture = SessionFixture::new();
        fixture.write_named_session("main.jsonl", "main task", false);
        fixture.write_named_session("sub.jsonl", "sub task", true);
        let db = fixture.path("index.sqlite3");
        build_index(&IndexOptions {
            output: db.clone(),
            sessions_root: fixture.sessions_root(),
            rebuild: false,
            quick_check: false,
            include_subsessions: false,
            include_empty_messages: false,
            include_exec: false,
        })
        .unwrap();

        let default_index = SearchIndex::open(&db, SessionView::default()).unwrap();
        let default_app = SelectorApp::new(default_index, ExecVisibility::Hidden).unwrap();
        assert!(!default_app.show_subsession_badges);

        let included_index = SearchIndex::open(
            &db,
            SessionView {
                include_subsessions: true,
                include_empty_messages: false,
            },
        )
        .unwrap();
        let included_app = SelectorApp::new(included_index, ExecVisibility::Hidden).unwrap();
        assert!(included_app.show_subsession_badges);
    }

    #[test]
    fn search_target_cycles_through_content_scopes() {
        let scopes = [
            SearchTarget::Metadata,
            SearchTarget::Content(ContentScope::All),
            SearchTarget::Content(ContentScope::User),
            SearchTarget::Content(ContentScope::Agent),
            SearchTarget::Content(ContentScope::Exec),
            SearchTarget::Metadata,
        ];

        for pair in scopes.windows(2) {
            assert_eq!(pair[0].next(), pair[1]);
        }
    }

    #[test]
    fn search_target_labels_are_visible() {
        assert_eq!(SearchTarget::Metadata.label(), "metadata");
        assert_eq!(
            SearchTarget::Content(ContentScope::Exec).label(),
            "content:exec"
        );
    }

    #[test]
    fn scrolled_segments_preserve_text_after_horizontal_offset() {
        let rows = sample_rows();
        let line = scrolled_segments(&metadata_segments(&rows[1], false), 13);
        let text = line
            .spans
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect::<Vec<_>>()
            .join("");

        assert!(text.starts_with("/repo/beta"));
    }

    #[test]
    fn search_cancel_restores_target_and_escape_clears_one_layer() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.handle_key(key(KeyCode::Char('/')));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.search_target, SearchTarget::Metadata);
        app.filters[1] = "repo".into();
        app.sort = Some((1, true));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.filters[1].is_empty());
        assert_eq!(app.sort, Some((1, true)));
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.sort, None);
    }

    #[test]
    fn session_details_are_modal_and_allow_exec_toggle() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.handle_key(key(KeyCode::Char('i')));
        assert!(app.show_details);
        render_at(&mut app, 100, 30);
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.exec_visibility, ExecVisibility::Shown);
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.show_details);
    }

    #[test]
    fn content_search_keeps_index_relevance_order() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        let expected: Vec<_> = app
            .search_index
            .search_content("selector", ContentScope::All)
            .unwrap()
            .into_iter()
            .map(|hit| hit.row.path)
            .collect();
        app.query = "selector".into();
        app.search_target = SearchTarget::Content(ContentScope::All);
        app.refresh_filter();
        assert_eq!(
            app.filtered
                .iter()
                .map(|row| row.path.clone())
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn header_selection_scrolls_into_view_and_returns_to_list() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        render_at(&mut app, 100, 18);
        app.handle_key(key(KeyCode::Char('s')));
        app.handle_key(key(KeyCode::Char('5')));
        assert!(app.metadata_scroll > 0);
        let start = 20 + 24 + 18 + 28 + 4 * 3;
        assert!(start >= app.metadata_scroll);
        assert!(start < app.metadata_scroll + usize::from(app.sessions_view_width));
        app.handle_key(key(KeyCode::Char('1')));
        assert_eq!(app.metadata_scroll, 0);
        app.handle_key(key(KeyCode::Down));
        assert!(!app.header);
    }

    #[test]
    fn header_sort_filter_and_cancel() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.handle_key(key(KeyCode::Char('s')));
        app.handle_key(key(KeyCode::Char('5')));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.sort, Some((4, true)));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.sort, Some((4, false)));
        app.handle_key(key(KeyCode::Char('/')));
        for ch in "readme".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(app.filtered.len(), 1);
        app.handle_key(key(KeyCode::Esc));
        assert!(app.filters[4].is_empty());
        assert_eq!(app.filtered.len(), 2);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.sort, None);
    }

    #[test]
    fn resume_command_uses_session_id() {
        let mut rows = sample_rows();
        rows[0].id = Some("019e6ce6-08f8-77e0-ba64-f303967970e0".to_string());

        assert_eq!(
            resume_command(&rows[0]).as_deref(),
            Some("cd '/repo/alpha' && codex resume '019e6ce6-08f8-77e0-ba64-f303967970e0'")
        );

        rows[0].id = None;
        assert_eq!(resume_command(&rows[0]), None);
    }

    #[test]
    fn selector_initial_visibility_matches_cli_state() {
        let (_hidden_fixture, hidden) = sample_app(ExecVisibility::Hidden);
        let (_shown_fixture, shown) = sample_app(ExecVisibility::Shown);

        assert_eq!(hidden.exec_visibility(), ExecVisibility::Hidden);
        assert_eq!(shown.exec_visibility(), ExecVisibility::Shown);
        assert_eq!(hidden.filtered.len(), 2);
        assert_eq!(shown.filtered.len(), 2);
    }

    #[test]
    fn message_half_page_and_end_follow_the_rendered_pane_height() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.filtered[0].first_message = (1..=30)
            .map(|line| format!("line {line:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.focus = PaneFocus::Message;

        render_at(&mut app, 100, 18);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.message_scroll, 7);

        app.handle_key(key(KeyCode::Char('G')));
        assert_eq!(app.message_scroll, 16);
    }

    #[test]
    fn sessions_half_page_follows_the_rendered_pane_height() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.filtered = vec![app.filtered[0].clone(); 20];
        app.list_state.select(Some(0));

        render_at(&mut app, 100, 18);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.selected_index(), Some(6));

        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(app.selected_index(), Some(0));

        app.handle_key(key(KeyCode::Char('G')));
        render_at(&mut app, 100, 18);
        assert_eq!(app.selected_index(), Some(19));
        assert_eq!(app.list_state.offset(), 7);
    }

    #[test]
    fn selector_e_toggles_only_in_normal_mode() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);

        assert_eq!(app.handle_key(key(KeyCode::Char('e'))), None);
        assert_eq!(app.exec_visibility(), ExecVisibility::Shown);

        app.handle_key(key(KeyCode::Char('/')));
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.exec_visibility(), ExecVisibility::Shown);
        assert_eq!(app.query, "e");

        app.handle_key(key(KeyCode::Enter));
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(app.exec_visibility(), ExecVisibility::Shown);
    }

    #[test]
    fn selector_help_is_modal_for_exec_toggle() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        let selected = app.selected_index();
        let focus = app.focus;

        app.handle_key(key(KeyCode::Char('?')));
        assert!(app.show_help);
        for code in [KeyCode::Char('e'), KeyCode::Char('j'), KeyCode::Tab] {
            assert_eq!(app.handle_key(key(code)), None);
        }
        assert_eq!(app.exec_visibility(), ExecVisibility::Hidden);
        assert_eq!(app.selected_index(), selected);
        assert_eq!(app.focus, focus);

        assert_eq!(app.handle_key(key(KeyCode::Esc)), None);
        assert!(!app.show_help);
    }

    #[test]
    fn selector_toggle_preserves_existing_state() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.list_state.select(Some(1));
        app.query = "selector".to_string();
        app.search_target = SearchTarget::Content(ContentScope::Agent);
        app.focus = PaneFocus::Message;
        app.metadata_scroll = 8;
        app.message_scroll = 5;
        app.status = Some("transient error".to_string());
        let total_rows = app.total_rows;
        let filtered = app.filtered.clone();

        app.handle_key(key(KeyCode::Char('e')));

        assert_eq!(app.exec_visibility(), ExecVisibility::Shown);
        assert_eq!(app.total_rows, total_rows);
        assert_eq!(app.filtered, filtered);
        assert_eq!(app.selected_index(), Some(1));
        assert_eq!(app.query, "selector");
        assert_eq!(
            app.search_target,
            SearchTarget::Content(ContentScope::Agent)
        );
        assert_eq!(app.focus, PaneFocus::Message);
        assert_eq!(app.metadata_scroll, 8);
        assert_eq!(app.message_scroll, 5);
        assert_eq!(app.status, None);
    }

    #[test]
    fn selector_toggle_is_safe_with_empty_search_result() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.query = "definitely-not-present".to_string();
        app.refresh_filter();
        app.mode = Mode::Normal;

        app.handle_key(key(KeyCode::Char('e')));

        assert!(app.filtered.is_empty());
        assert_eq!(app.selected_index(), None);
        assert_eq!(app.exec_visibility(), ExecVisibility::Shown);
    }

    #[test]
    fn query_error_preserves_previous_results_and_selection() {
        let (_fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.search_target = SearchTarget::Content(ContentScope::All);
        app.query = "fix".to_owned();
        app.refresh_filter();
        let filtered = app.filtered.clone();
        let selected = app.selected_index();
        app.message_scroll = 7;

        app.query = "---".to_owned();
        app.refresh_filter();

        assert_eq!(app.filtered, filtered);
        assert_eq!(app.selected_index(), selected);
        assert_eq!(app.message_scroll, 7);
        assert_eq!(
            app.status.as_deref(),
            Some("search query error: query contains no searchable token")
        );
    }

    #[test]
    fn database_error_preserves_previous_results_and_selection() {
        let (fixture, mut app) = sample_app(ExecVisibility::Hidden);
        app.search_target = SearchTarget::Content(ContentScope::All);
        let filtered = app.filtered.clone();
        let selected = app.selected_index();
        app.message_scroll = 4;
        let conn = rusqlite::Connection::open(fixture.path("index.sqlite3")).unwrap();
        conn.execute(
            "UPDATE sessions SET first_message = first_message || ' external'",
            [],
        )
        .unwrap();
        drop(conn);

        app.query = "fix".to_owned();
        app.refresh_filter();

        assert_eq!(app.filtered, filtered);
        assert_eq!(app.selected_index(), selected);
        assert_eq!(app.message_scroll, 4);
        assert!(
            app.status
                .as_deref()
                .unwrap()
                .starts_with("search failed: FTS index is dirty")
        );
    }
}
