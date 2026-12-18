//! Multi-source Server Log tails for single-server and multi-channel worlds.
//!
//! Single Server keeps `server.log`. Multi-Channel World tails Director,
//! Auth (when present), and each channel log under `logs/dev-tools/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::config::ACTIVITY_VIEW_LINES;
use crate::log_tail::FileTail;
use crate::world::{WorldServiceKey, WorldTopology};

/// Which Server Log stream the Hub is viewing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ServerLogSource {
    /// Merged view of every active multi-channel service log.
    All,
    /// Single-server `server.log`.
    Server,
    Director,
    Lobby,
    Auth,
    Channel(u32),
}

impl ServerLogSource {
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::All => "All Services".to_string(),
            Self::Server => "Server".to_string(),
            Self::Director => "Director".to_string(),
            Self::Lobby => "Lobby".to_string(),
            Self::Auth => "Auth".to_string(),
            Self::Channel(id) => format!("Channel {id}"),
        }
    }

    #[must_use]
    pub fn tag(self) -> String {
        match self {
            Self::All => "[All]".to_string(),
            Self::Server => "[Server]".to_string(),
            Self::Director => "[Director]".to_string(),
            Self::Lobby => "[Lobby]".to_string(),
            Self::Auth => "[Auth]".to_string(),
            Self::Channel(id) => format!("[CH {id}]"),
        }
    }

    #[must_use]
    fn file_name(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Server => Some("server.log"),
            Self::Director => Some("director.log"),
            Self::Lobby => Some("lobby.log"),
            Self::Auth => Some("auth.log"),
            Self::Channel(id) => Some(channel_log_file(id)),
        }
    }

    #[must_use]
    fn from_service_key(key: WorldServiceKey) -> Self {
        match key {
            WorldServiceKey::Director => Self::Director,
            WorldServiceKey::Lobby => Self::Lobby,
            WorldServiceKey::Auth => Self::Auth,
            WorldServiceKey::Channel(id) => Self::Channel(id),
        }
    }
}

fn channel_log_file(index: u32) -> &'static str {
    match index {
        1 => "channel-1.log",
        2 => "channel-2.log",
        3 => "channel-3.log",
        4 => "channel-4.log",
        5 => "channel-5.log",
        6 => "channel-6.log",
        7 => "channel-7.log",
        8 => "channel-8.log",
        9 => "channel-9.log",
        _ => "channel.log",
    }
}

/// Bounded multi-source Server Log state owned by [`HubSession`](crate::session::HubSession).
#[derive(Debug)]
pub struct ServerLogConsole {
    selected: ServerLogSource,
    single: FileTail,
    multi: HashMap<ServerLogSource, FileTail>,
    log_dir: PathBuf,
}

impl ServerLogConsole {
    #[must_use]
    pub fn new(log_dir: PathBuf) -> Self {
        Self {
            selected: ServerLogSource::Server,
            single: FileTail::new(log_dir.join("server.log"), "server"),
            multi: HashMap::new(),
            log_dir,
        }
    }

    #[must_use]
    pub fn selected(&self) -> ServerLogSource {
        self.selected
    }

    pub fn set_selected(&mut self, source: ServerLogSource) {
        self.selected = source;
    }

    /// Rebuild multi-channel tails from the live topology without resetting
    /// offsets for sources that already exist.
    pub fn sync_topology(&mut self, topology: WorldTopology, services: &[WorldServiceKey]) {
        match topology {
            WorldTopology::Single => {
                self.multi.clear();
                if !matches!(
                    self.selected,
                    ServerLogSource::Server | ServerLogSource::All
                ) {
                    self.selected = ServerLogSource::Server;
                }
                if self.selected == ServerLogSource::All {
                    self.selected = ServerLogSource::Server;
                }
            }
            WorldTopology::Multi => {
                let mut wanted = Vec::new();
                wanted.push(ServerLogSource::Director);
                for key in services {
                    let source = ServerLogSource::from_service_key(*key);
                    if !wanted.contains(&source) {
                        wanted.push(source);
                    }
                }
                self.multi.retain(|source, _| wanted.contains(source));
                for source in wanted {
                    if source == ServerLogSource::All {
                        continue;
                    }
                    self.multi.entry(source).or_insert_with(|| {
                        let name = source.file_name().expect("concrete source");
                        FileTail::new(self.log_dir.join(name), &source.tag())
                    });
                }
                if matches!(self.selected, ServerLogSource::Server)
                    || (self.selected != ServerLogSource::All
                        && !self.multi.contains_key(&self.selected))
                {
                    self.selected = ServerLogSource::All;
                }
            }
        }
    }

    pub fn poll(&mut self) {
        self.single.poll();
        for tail in self.multi.values_mut() {
            tail.poll();
        }
    }

    pub fn clear_view(&mut self) {
        match self.selected {
            ServerLogSource::All if !self.multi.is_empty() => {
                for tail in self.multi.values_mut() {
                    tail.clear_view();
                }
            }
            ServerLogSource::Server | ServerLogSource::All => self.single.clear_view(),
            other => {
                if let Some(tail) = self.multi.get_mut(&other) {
                    tail.clear_view();
                }
            }
        }
    }

    #[must_use]
    pub fn view_lines(&self, topology: WorldTopology) -> Vec<String> {
        match topology {
            WorldTopology::Single => self.single.view_lines(),
            WorldTopology::Multi => match self.selected {
                ServerLogSource::All => self.merge_multi(),
                ServerLogSource::Server => self.single.view_lines(),
                other => self
                    .multi
                    .get(&other)
                    .map(FileTail::view_lines)
                    .unwrap_or_default(),
            },
        }
    }

    #[must_use]
    pub fn source_choices(&self, topology: WorldTopology) -> Vec<ServerLogSource> {
        match topology {
            WorldTopology::Single => vec![ServerLogSource::Server],
            WorldTopology::Multi => {
                let mut sources = vec![ServerLogSource::All];
                let mut rest: Vec<_> = self.multi.keys().copied().collect();
                rest.sort_by_key(|source| match *source {
                    ServerLogSource::Director => (0, 0),
                    ServerLogSource::Lobby => (1, 0),
                    ServerLogSource::Auth => (2, 0),
                    ServerLogSource::Channel(id) => (3, id),
                    _ => (9, 0),
                });
                sources.extend(rest);
                sources
            }
        }
    }

    /// Path to open for the current selection (file or log directory).
    #[must_use]
    pub fn open_path(&self, topology: WorldTopology) -> PathBuf {
        match (topology, self.selected) {
            (WorldTopology::Single, _) => self.log_dir.join("server.log"),
            (WorldTopology::Multi, ServerLogSource::All) => self.log_dir.clone(),
            (_, source) => source
                .file_name()
                .map(|name| self.log_dir.join(name))
                .unwrap_or_else(|| self.log_dir.clone()),
        }
    }

    #[must_use]
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    fn merge_multi(&self) -> Vec<String> {
        let mut merged = Vec::new();
        let mut keys: Vec<_> = self.multi.keys().copied().collect();
        keys.sort_by_key(|source| match *source {
            ServerLogSource::Director => (0, 0),
            ServerLogSource::Auth => (1, 0),
            ServerLogSource::Channel(id) => (2, id),
            _ => (9, 0),
        });
        let mut historical = Vec::new();
        let mut current = Vec::new();
        for (source_ord, source) in keys.into_iter().enumerate() {
            let Some(tail) = self.multi.get(&source) else {
                continue;
            };
            let lines = tail.view_lines();
            let (old, new) = split_run_lines(&lines);
            for (index, line) in old.into_iter().enumerate() {
                historical.push((source_ord, index, line));
            }
            for (index, line) in new.into_iter().enumerate() {
                current.push((leading_hms_secs(&line), source_ord, index, line));
            }
        }
        historical.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        current.sort_by(|a, b| match (a.0, b.0) {
            (Some(left), Some(right)) => left.cmp(&right).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)),
            (None, None) => a.1.cmp(&b.1).then(a.2.cmp(&b.2)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
        });
        if !historical.is_empty() {
            merged.push("--- historical run (no event time) ---".to_string());
            merged.extend(historical.into_iter().map(|(_, _, line)| line));
            if !current.is_empty() {
                merged.push("--- current run ---".to_string());
            }
        }
        merged.extend(current.into_iter().map(|(_, _, _, line)| line));
        let skip = merged.len().saturating_sub(ACTIVITY_VIEW_LINES);
        merged.into_iter().skip(skip).collect()
    }
}

fn split_run_lines(lines: &[String]) -> (Vec<String>, Vec<String>) {
    let separator = lines
        .iter()
        .rposition(|line| line.contains("PURGATORY RUN unix="));
    match separator {
        Some(index) => (lines[..=index].to_vec(), lines[index + 1..].to_vec()),
        None => (Vec::new(), lines.to_vec()),
    }
}

fn leading_hms_secs(line: &str) -> Option<u32> {
    let hms = line.split_once(' ')?.0;
    let bytes = hms.as_bytes();
    if bytes.len() != 8 || bytes.get(2) != Some(&b':') || bytes.get(5) != Some(&b':') {
        return None;
    }
    let hours: u32 = hms[0..2].parse().ok()?;
    let minutes: u32 = hms[3..5].parse().ok()?;
    let seconds: u32 = hms[6..8].parse().ok()?;
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    Some(hours * 3600 + minutes * 60 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("purgatory-server-log-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn single_server_reads_server_log() {
        let dir = temp_dir("single");
        fs::write(dir.join("server.log"), "ready\n").unwrap();
        let mut console = ServerLogConsole::new(dir);
        console.sync_topology(WorldTopology::Single, &[]);
        console.poll();
        let lines = console.view_lines(WorldTopology::Single);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("ready") && l.contains("server |"))
        );
    }

    #[test]
    fn multi_all_tags_director_and_channels() {
        let dir = temp_dir("multi");
        fs::write(dir.join("director.log"), "director up\n").unwrap();
        fs::write(dir.join("channel-1.log"), "ch1 up\n").unwrap();
        fs::write(dir.join("channel-2.log"), "ch2 up\n").unwrap();
        let mut console = ServerLogConsole::new(dir);
        console.sync_topology(
            WorldTopology::Multi,
            &[
                WorldServiceKey::Director,
                WorldServiceKey::Channel(1),
                WorldServiceKey::Channel(2),
            ],
        );
        console.set_selected(ServerLogSource::All);
        console.poll();
        let lines = console.view_lines(WorldTopology::Multi);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("[Director]") && l.contains("director up"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("[CH 1]") && l.contains("ch1 up"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("[CH 2]") && l.contains("ch2 up"))
        );
    }

    #[test]
    fn switching_source_and_clear_view() {
        let dir = temp_dir("switch");
        fs::write(dir.join("director.log"), "one\n").unwrap();
        fs::write(dir.join("channel-1.log"), "two\n").unwrap();
        let mut console = ServerLogConsole::new(dir.clone());
        console.sync_topology(
            WorldTopology::Multi,
            &[WorldServiceKey::Director, WorldServiceKey::Channel(1)],
        );
        console.poll();
        console.set_selected(ServerLogSource::Director);
        assert!(
            console
                .view_lines(WorldTopology::Multi)
                .iter()
                .any(|l| l.contains("one"))
        );
        console.clear_view();
        assert!(console.view_lines(WorldTopology::Multi).is_empty());
        // Channel log remains until its own clear.
        console.set_selected(ServerLogSource::Channel(1));
        assert!(
            console
                .view_lines(WorldTopology::Multi)
                .iter()
                .any(|l| l.contains("two"))
        );
        console.clear_view();
        assert!(console.view_lines(WorldTopology::Multi).is_empty());
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("channel-1.log"))
            .unwrap();
        writeln!(f, "three").unwrap();
        drop(f);
        console.poll();
        let lines = console.view_lines(WorldTopology::Multi);
        assert!(lines.iter().any(|l| l.contains("three")));
        assert!(
            !lines.iter().any(|l| l.contains("two")),
            "cleared historical lines must not reappear"
        );
    }

    #[test]
    fn missing_files_and_no_duplicates_on_poll() {
        let dir = temp_dir("missing");
        let mut console = ServerLogConsole::new(dir.clone());
        console.sync_topology(
            WorldTopology::Multi,
            &[WorldServiceKey::Director, WorldServiceKey::Channel(1)],
        );
        console.poll();
        assert!(console.view_lines(WorldTopology::Multi).is_empty());
        fs::write(dir.join("director.log"), "line\n").unwrap();
        console.poll();
        console.poll();
        let lines = console.view_lines(WorldTopology::Multi);
        assert_eq!(lines.iter().filter(|l| l.contains("line")).count(), 1);
    }

    #[test]
    fn source_choices_follow_topology() {
        let dir = temp_dir("choices");
        let mut console = ServerLogConsole::new(dir);
        console.sync_topology(WorldTopology::Single, &[]);
        assert_eq!(
            console.source_choices(WorldTopology::Single),
            vec![ServerLogSource::Server]
        );
        console.sync_topology(
            WorldTopology::Multi,
            &[
                WorldServiceKey::Auth,
                WorldServiceKey::Director,
                WorldServiceKey::Channel(2),
                WorldServiceKey::Channel(1),
            ],
        );
        assert_eq!(
            console.source_choices(WorldTopology::Multi),
            vec![
                ServerLogSource::All,
                ServerLogSource::Director,
                ServerLogSource::Auth,
                ServerLogSource::Channel(1),
                ServerLogSource::Channel(2),
            ]
        );
    }

    #[test]
    fn merged_view_orders_the_current_run_by_time_and_keeps_history_unstamped() {
        let dir = temp_dir("chrono");
        fs::write(
            dir.join("director.log"),
            "\
old director
======== PURGATORY RUN unix=100 service=Director log=director.log version=13.1.0 ========
12:00:05 zebra late
",
        )
        .unwrap();
        fs::write(
            dir.join("channel-1.log"),
            "\
old channel
======== PURGATORY RUN unix=101 service=Channel log=channel-1.log version=13.1.0 ========
12:00:01 zebra
12:00:01 alpha
",
        )
        .unwrap();
        let mut console = ServerLogConsole::new(dir);
        console.sync_topology(
            WorldTopology::Multi,
            &[WorldServiceKey::Director, WorldServiceKey::Channel(1)],
        );
        console.set_selected(ServerLogSource::All);
        console.poll();
        let lines = console.view_lines(WorldTopology::Multi);
        let historical = lines
            .iter()
            .position(|line| line.contains("old director"))
            .expect("historical director line");
        let current = lines
            .iter()
            .position(|line| line.contains("--- current run ---"))
            .expect("current section");
        assert!(historical < current);
        assert!(
            !lines[historical]
                .as_bytes()
                .get(2)
                .is_some_and(|b| *b == b':'),
            "historical line must not gain a poll-time clock: {}",
            lines[historical]
        );
        let zebra = lines
            .iter()
            .position(|line| line.contains("12:00:01") && line.contains("zebra"))
            .expect("same-second zebra");
        let alpha = lines
            .iter()
            .position(|line| line.contains("12:00:01") && line.contains("alpha"))
            .expect("same-second alpha");
        let late = lines
            .iter()
            .position(|line| line.contains("12:00:05"))
            .expect("later line");
        assert!(zebra < alpha, "same-second lines keep file order");
        assert!(alpha < late, "later clock time follows, not source name");
    }
}
