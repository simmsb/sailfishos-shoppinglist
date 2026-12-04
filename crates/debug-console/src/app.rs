//! The console's state, and what keys and commands do to it.

use std::collections::VecDeque;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ractor::ActorRef;
use shoppinglist_core::{
    mesh::synced_state::SyncedStateMsg,
    models::{ShoppingListId, ShoppingListWithId},
};
use tokio::sync::mpsc;
use tracing::Level;

use crate::{
    commands::{self, ArgKind, COMMANDS, Effect, Job, Outcome},
    logs::{self, Filter},
};

const LOG_CAPACITY: usize = 5000;
const HISTORY_CAPACITY: usize = 200;

const FILTER_WORDS: &[&str] = &[
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "off",
    "debug_console=",
    "shoppinglist_core=",
    "iroh=",
    "iroh_docs=",
    "iroh_gossip=",
    "iroh_blobs=",
    "ractor=",
];
const FILTER_LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error", "off"];

pub enum AppEvent {
    /// Something in the synced state changed.
    Changed,
    Lists(Result<Vec<ShoppingListWithId>, String>),
    Finished(Result<Outcome, String>),
}

pub enum LogEntry {
    Log { level: Option<Level>, text: String },
    Command(String),
    Output(String),
    Error(String),
}

pub struct Candidate {
    /// Replaces the word being completed.
    pub insert: String,
    pub label: String,
    pub hint: String,
    /// Whether another argument follows.
    pub then_space: bool,
}

pub struct App {
    synced_state: ActorRef<SyncedStateMsg>,
    tx: mpsc::UnboundedSender<AppEvent>,
    filter: Filter,

    pub lists: Vec<ShoppingListWithId>,
    pub lists_loaded: bool,
    pub open: Option<ShoppingListId>,
    refreshing: bool,
    refresh_again: bool,

    pub log: VecDeque<LogEntry>,
    /// How many lines up from the bottom the log pane is scrolled.
    pub log_scroll: usize,
    pub log_height: usize,

    pub input: String,
    /// Byte offset into `input`, always on a char boundary.
    pub cursor: usize,
    history: VecDeque<String>,
    history_pos: Option<usize>,
    history_draft: String,

    pub completions: Vec<Candidate>,
    /// Byte offset of the word being completed.
    pub completion_start: usize,
    pub completion_selected: usize,
    completion_open: bool,

    pub running: usize,
    pub quit: bool,
    /// Share links to put on the clipboard.
    pub to_copy: Vec<String>,
    /// Every share link made this session, printed again on exit as they're
    /// awkward to select out of the log pane.
    pub share_links: Vec<String>,
}

impl App {
    pub fn new(
        synced_state: ActorRef<SyncedStateMsg>,
        tx: mpsc::UnboundedSender<AppEvent>,
        filter: Filter,
    ) -> Self {
        let mut app = Self {
            synced_state,
            tx,
            filter,
            lists: Vec::new(),
            lists_loaded: false,
            open: None,
            refreshing: false,
            refresh_again: false,
            log: VecDeque::new(),
            log_scroll: 0,
            log_height: 0,
            input: String::new(),
            cursor: 0,
            history: VecDeque::new(),
            history_pos: None,
            history_draft: String::new(),
            completions: Vec::new(),
            completion_start: 0,
            completion_selected: 0,
            completion_open: false,
            running: 0,
            quit: false,
            to_copy: Vec::new(),
            share_links: Vec::new(),
        };
        app.output("type `help` for the commands, tab completes, PgUp/PgDn scroll the logs");
        app.refresh();
        app
    }

    pub fn filter(&self) -> &str {
        self.filter.current()
    }

    pub fn open_list(&self) -> Option<&ShoppingListWithId> {
        let id = self.open?;
        self.lists.iter().find(|list| list.id == id)
    }

    pub fn show_completions(&self) -> bool {
        self.completion_open && !self.completions.is_empty()
    }

    // --- logs ---------------------------------------------------------------

    fn push_log(&mut self, entry: LogEntry) {
        if self.log.len() == LOG_CAPACITY {
            self.log.pop_front();
        }
        self.log.push_back(entry);
        // Keep the view still while scrolled up.
        if self.log_scroll > 0 {
            self.log_scroll += 1;
        }
    }

    pub fn log_line(&mut self, text: String) {
        let level = logs::level_of(&text);
        self.push_log(LogEntry::Log { level, text });
    }

    fn output(&mut self, text: impl Into<String>) {
        self.push_log(LogEntry::Output(text.into()));
    }

    fn error(&mut self, text: impl Into<String>) {
        self.push_log(LogEntry::Error(text.into()));
    }

    fn scroll_logs(&mut self, up: isize) {
        self.log_scroll = self.log_scroll.saturating_add_signed(up);
    }

    // --- events -------------------------------------------------------------

    pub fn handle(&mut self, event: AppEvent) {
        match event {
            AppEvent::Changed => self.refresh(),
            AppEvent::Lists(result) => {
                self.refreshing = false;
                match result {
                    Ok(lists) => {
                        self.lists = lists;
                        self.lists_loaded = true;
                    }
                    Err(err) => self.error(format!("could not list the shopping lists: {err}")),
                }
                if std::mem::take(&mut self.refresh_again) {
                    self.refresh();
                }
                self.update_completions();
            }
            AppEvent::Finished(result) => {
                self.running -= 1;
                match result {
                    Ok(outcome) => {
                        if let Some(link) = outcome.share_link {
                            self.to_copy.push(link.clone());
                            self.share_links.push(link);
                        }
                        for line in outcome.output {
                            self.output(line);
                        }
                        match outcome.effect {
                            Effect::None => {}
                            Effect::Open(id) => self.open = Some(id),
                            Effect::Removed(id) => {
                                if self.open == Some(id) {
                                    self.open = None;
                                }
                            }
                        }
                    }
                    Err(err) => self.error(err),
                }
                self.refresh();
            }
        }
    }

    fn refresh(&mut self) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let synced_state = self.synced_state.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let lists = commands::fetch_lists(synced_state)
                .await
                .map_err(|err| format!("{err:?}"));
            let _ = tx.send(AppEvent::Lists(lists));
        });
    }

    pub fn handle_terminal(&mut self, event: Event) {
        let Event::Key(key) = event else { return };
        if key.kind == KeyEventKind::Release {
            return;
        }
        self.handle_key(key);
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let page = self.log_height.saturating_sub(1).max(1) as isize;
        match key.code {
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Char('d') if ctrl && self.input.is_empty() => self.quit = true,
            KeyCode::Char('l') if ctrl => self.log.clear(),
            KeyCode::PageUp => self.scroll_logs(page),
            KeyCode::PageDown => self.scroll_logs(-page),
            KeyCode::Up if shift => self.scroll_logs(1),
            KeyCode::Down if shift => self.scroll_logs(-1),
            KeyCode::End if ctrl => self.log_scroll = 0,
            KeyCode::Enter => self.submit(),
            KeyCode::Tab => self.tab(),
            KeyCode::BackTab => self.move_selection(-1),
            KeyCode::Esc => {
                if self.show_completions() {
                    self.completion_open = false;
                } else {
                    self.set_input(String::new());
                }
            }
            KeyCode::Up if self.show_completions() => self.move_selection(-1),
            KeyCode::Down if self.show_completions() => self.move_selection(1),
            KeyCode::Up => self.history(1),
            KeyCode::Down => self.history(-1),
            KeyCode::Left => self.cursor = self.prev_boundary(),
            KeyCode::Right => self.cursor = self.next_boundary(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.input.len(),
            KeyCode::Char('u') if ctrl => self.edit(|app| {
                app.input.drain(..app.cursor);
                app.cursor = 0;
            }),
            KeyCode::Char('k') if ctrl => self.edit(|app| app.input.truncate(app.cursor)),
            KeyCode::Char('w') if ctrl => self.edit(|app| {
                let before = app.input[..app.cursor].trim_end();
                let start = before.rfind(' ').map_or(0, |space| space + 1);
                app.input.drain(start..app.cursor);
                app.cursor = start;
            }),
            KeyCode::Backspace => self.edit(|app| {
                let start = app.prev_boundary();
                app.input.drain(start..app.cursor);
                app.cursor = start;
            }),
            KeyCode::Delete => self.edit(|app| {
                let end = app.next_boundary();
                app.input.drain(app.cursor..end);
            }),
            KeyCode::Char(c) if !ctrl => {
                self.edit(|app| {
                    app.input.insert(app.cursor, c);
                    app.cursor += c.len_utf8();
                });
                self.completion_open = true;
                self.hide_exact_completion();
            }
            _ => {}
        }
    }

    // --- input line ---------------------------------------------------------

    fn prev_boundary(&self) -> usize {
        self.input[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_boundary(&self) -> usize {
        self.input[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn edit(&mut self, f: impl FnOnce(&mut Self)) {
        f(self);
        self.history_pos = None;
        self.update_completions();
    }

    fn set_input(&mut self, input: String) {
        self.cursor = input.len();
        self.input = input;
        self.completion_open = false;
        self.update_completions();
    }

    fn history(&mut self, back: isize) {
        let pos = match (self.history_pos, back) {
            (None, 1) if !self.history.is_empty() => {
                self.history_draft = self.input.clone();
                Some(0)
            }
            (None, _) => return,
            (Some(pos), 1) => Some((pos + 1).min(self.history.len() - 1)),
            (Some(0), _) => None,
            (Some(pos), _) => Some(pos - 1),
        };
        let text = match pos {
            Some(pos) => self.history[pos].clone(),
            None => self.history_draft.clone(),
        };
        self.set_input(text);
        self.history_pos = pos;
    }

    // --- completion ---------------------------------------------------------

    fn tab(&mut self) {
        if self.show_completions() {
            self.accept_completion();
        } else {
            self.completion_open = true;
            if self.completions.len() == 1 {
                self.accept_completion();
            }
        }
    }

    fn move_selection(&mut self, by: isize) {
        if self.completions.is_empty() {
            return;
        }
        self.completion_open = true;
        let len = self.completions.len() as isize;
        self.completion_selected =
            (self.completion_selected as isize + by).rem_euclid(len) as usize;
    }

    fn accept_completion(&mut self) {
        let Some(candidate) = self.completions.get(self.completion_selected) else {
            return;
        };
        let mut insert = candidate.insert.clone();
        let then_space = candidate.then_space;
        if then_space && !self.input[self.cursor..].starts_with(' ') {
            insert.push(' ');
        }
        self.input
            .replace_range(self.completion_start..self.cursor, &insert);
        self.cursor = self.completion_start + insert.len();
        self.history_pos = None;
        // A filter target is followed by its level.
        self.completion_open = then_space || insert.ends_with('=');
        self.update_completions();
        self.hide_exact_completion();
    }

    /// Nothing to offer when the only candidate is what's already typed.
    fn hide_exact_completion(&mut self) {
        if let [only] = self.completions.as_slice()
            && self.input[self.completion_start..self.cursor] == only.insert
            && !only.then_space
        {
            self.completion_open = false;
        }
    }

    fn update_completions(&mut self) {
        self.completion_selected = 0;
        let before = &self.input[..self.cursor];
        let leading = before.len() - before.trim_start().len();
        let before = before.trim_start();

        let Some((command, rest)) = before.split_once(' ') else {
            self.completion_start = leading;
            self.completions = self.command_candidates(before, true);
            return;
        };
        let rest_start = self.cursor - rest.len();
        let rest_trimmed = rest.trim_start();
        let arg_start = rest_start + (rest.len() - rest_trimmed.len());
        let Some(spec) = commands::spec(command) else {
            self.completions = Vec::new();
            return;
        };

        self.completion_start = arg_start;
        self.completions = match spec.arg {
            ArgKind::List | ArgKind::OptionalList => self.list_candidates(rest_trimmed),
            ArgKind::Item | ArgKind::ItemThenText if !rest_trimmed.contains(' ') => {
                self.item_candidates(rest_trimmed, spec.arg == ArgKind::ItemThenText)
            }
            ArgKind::Command if !rest_trimmed.contains(' ') => {
                self.command_candidates(rest_trimmed, false)
            }
            ArgKind::Filter => {
                let word_start = rest_trimmed.rfind([',', ' ']).map_or(0, |index| index + 1);
                self.completion_start = arg_start + word_start;
                filter_candidates(&rest_trimmed[word_start..])
            }
            _ => Vec::new(),
        };
    }

    fn command_candidates(&self, typed: &str, then_space: bool) -> Vec<Candidate> {
        let list_open = self.open.is_some();
        COMMANDS
            .iter()
            .filter(|spec| spec.available(list_open) && spec.name.starts_with(typed))
            .map(|spec| Candidate {
                insert: spec.name.to_owned(),
                label: spec.usage(),
                hint: spec.about.to_owned(),
                then_space: then_space && spec.arg != ArgKind::None,
            })
            .collect()
    }

    fn list_candidates(&self, typed: &str) -> Vec<Candidate> {
        let typed = typed.to_lowercase();
        self.lists
            .iter()
            .enumerate()
            .filter(|(index, list)| {
                (index + 1).to_string().starts_with(&typed)
                    || list.inner.name.to_lowercase().contains(&typed)
                    || list.id.to_string().starts_with(&typed)
            })
            .map(|(index, list)| Candidate {
                insert: (index + 1).to_string(),
                label: (index + 1).to_string(),
                hint: list.inner.name.clone(),
                then_space: false,
            })
            .collect()
    }

    fn item_candidates(&self, typed: &str, then_space: bool) -> Vec<Candidate> {
        let Some(list) = self.open_list() else {
            return Vec::new();
        };
        let typed = typed.to_lowercase();
        let (incomplete, completed) = commands::ordered_items(&list.inner);
        incomplete
            .iter()
            .chain(&completed)
            .enumerate()
            .filter(|(index, item)| {
                (index + 1).to_string().starts_with(&typed)
                    || item.name.to_lowercase().contains(&typed)
            })
            .map(|(index, item)| Candidate {
                insert: (index + 1).to_string(),
                label: (index + 1).to_string(),
                hint: item.name.clone(),
                then_space,
            })
            .collect()
    }

    // --- commands -----------------------------------------------------------

    fn submit(&mut self) {
        let line = self.input.trim().to_owned();
        self.set_input(String::new());
        self.history_pos = None;
        if line.is_empty() {
            return;
        }
        if self.history.front() != Some(&line) {
            self.history.push_front(line.clone());
            self.history.truncate(HISTORY_CAPACITY);
        }
        self.log_scroll = 0;
        self.push_log(LogEntry::Command(line.clone()));
        if let Err(err) = self.run(&line) {
            self.error(err);
        }
    }

    fn run(&mut self, line: &str) -> Result<(), String> {
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let command = if command == "exit" { "quit" } else { command };
        let spec = commands::spec(command)
            .ok_or_else(|| format!("unknown command {command:?}, try `help`"))?;
        if !spec.available(self.open.is_some()) {
            return Err(format!(
                "`{command}` needs an open shopping list, use `open <list>`"
            ));
        }
        let needs_arg = |what: &str| {
            if rest.is_empty() {
                Err(format!("Usage: {} ({what} is missing)", spec.usage()))
            } else {
                Ok(rest.to_owned())
            }
        };

        let job = match command {
            "help" => return self.help(rest),
            "quit" => {
                self.quit = true;
                return Ok(());
            }
            "clear" => {
                self.log.clear();
                return Ok(());
            }
            "filter" => {
                match rest {
                    "" => {}
                    "reset" => self.filter.set(logs::DEFAULT_FILTER)?,
                    directives => self.filter.set(directives)?,
                }
                self.output(format!("log filter: {}", self.filter.current()));
                return Ok(());
            }
            "open" => {
                self.open = Some(commands::find_list(&self.lists, rest)?);
                return Ok(());
            }
            "close" => {
                self.open = None;
                return Ok(());
            }
            "new" => Job::New(needs_arg("<name>")?),
            "import" => Job::Import(needs_arg("<link>")?),
            "report" => Job::Report,
            "remove" => match (rest, self.open) {
                ("", Some(open)) => Job::Remove(open),
                ("", None) => return Err("Usage: remove <list> (no list is open)".to_owned()),
                (selector, _) => Job::Remove(commands::find_list(&self.lists, selector)?),
            },
            _ => {
                let list = self
                    .open_list()
                    .ok_or("The open shopping list isn't available right now")?;
                let id = list.id;
                let item = |number| commands::item_by_number(&list.inner, number);
                match command {
                    "add" => Job::add(id, &list.inner, &needs_arg("<item>")?),
                    "rename" => {
                        let (number, name) = rest
                            .split_once(' ')
                            .ok_or_else(|| format!("Usage: {}", spec.usage()))?;
                        Job::RenameItem {
                            list: id,
                            id: item(number)?,
                            name: name.trim().to_owned(),
                        }
                    }
                    "check" | "uncheck" => Job::SetCompleted {
                        list: id,
                        id: item(&needs_arg("<n>")?)?,
                        completed: command == "check",
                    },
                    "delete" => Job::Delete {
                        list: id,
                        id: item(&needs_arg("<n>")?)?,
                    },
                    "clear-completed" => Job::ClearCompleted(id),
                    "title" => Job::Title {
                        list: id,
                        name: needs_arg("<name>")?,
                    },
                    "share" => Job::Share(id),
                    _ => unreachable!("every command is handled"),
                }
            }
        };

        self.running += 1;
        let synced_state = self.synced_state.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = job
                .run(synced_state)
                .await
                .map_err(|err| format!("{err:?}"));
            let _ = tx.send(AppEvent::Finished(result));
        });
        Ok(())
    }

    fn help(&mut self, command: &str) -> Result<(), String> {
        if !command.is_empty() {
            let spec =
                commands::spec(command).ok_or_else(|| format!("unknown command {command:?}"))?;
            self.output(format!("{} — {}", spec.usage(), spec.about));
            return Ok(());
        }
        let width = COMMANDS
            .iter()
            .map(|spec| spec.usage().len())
            .max()
            .unwrap_or(0);
        for (title, scope) in [
            ("commands:", commands::Scope::Anywhere),
            ("with a shopping list open:", commands::Scope::OpenList),
        ] {
            self.output(title);
            for spec in COMMANDS.iter().filter(|spec| spec.scope == scope) {
                self.output(format!("  {:width$}  {}", spec.usage(), spec.about));
            }
        }
        self.output("<list> is a number, a name, or the start of an id; <n> is an item number.");
        self.output("keys: tab completes, ↑/↓ history, PgUp/PgDn or shift+↑/↓ scroll logs, ctrl+end follows logs, ctrl+c quits");
        Ok(())
    }
}

fn filter_candidates(word: &str) -> Vec<Candidate> {
    let words: Vec<String> = match word.split_once('=') {
        Some((target, level)) => FILTER_LEVELS
            .iter()
            .filter(|candidate| candidate.starts_with(level))
            .map(|candidate| format!("{target}={candidate}"))
            .collect(),
        None => FILTER_WORDS
            .iter()
            .filter(|candidate| candidate.starts_with(word))
            .map(|candidate| (*candidate).to_owned())
            .collect(),
    };
    words
        .into_iter()
        .map(|word| Candidate {
            label: word.clone(),
            then_space: false,
            insert: word,
            hint: String::new(),
        })
        .collect()
}
