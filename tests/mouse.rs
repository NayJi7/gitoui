//! The mouse on the commit graph, in the real binary run in a
//! pseudo-terminal: a quick click opens and draws a commit, and the wheel and
//! the clicks over the graph above a commit's details or the uncommitted
//! changes act on the graph. Mouse reports are sent as a terminal sends them
//! (SGR, 1-based cells).
#![cfg(unix)]

use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, CommandBuilder, PtySize};

const ROWS: u16 = 40;
const COLS: u16 = 120;

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

/// A repository of `count` commits, `commit number NN`, with a change not
/// committed yet.
fn repo(dir: &Path, count: usize) -> std::path::PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for i in 0..count {
        std::fs::write(repo.join(format!("f{}", i % 5)), format!("{i}\n")).unwrap();
        git(&repo, &["add", "."]);
        git(
            &repo,
            &["commit", "-q", "-m", &format!("commit number {i:02}")],
        );
    }
    std::fs::write(repo.join("f0"), "not committed\n").unwrap();
    repo
}

struct Tui {
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    parser: Arc<Mutex<vt100::Parser>>,
    _dir: tempfile::TempDir,
}

impl Tui {
    fn start(commits: usize) -> Tui {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo(dir.path(), commits);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("pty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_gitoui"));
        cmd.args(["--graph-renderer", "ascii", "--no-update-check"]);
        cmd.cwd(&repo);
        // Nothing of the real user's config or cache is read or written.
        cmd.env("HOME", &home);
        cmd.env("XDG_CONFIG_HOME", home.join("config"));
        cmd.env("XDG_CACHE_HOME", home.join("cache"));
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd).expect("spawn gitoui");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("reader");
        let writer = Arc::new(Mutex::new(pair.master.take_writer().expect("writer")));
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            std::num::NonZeroU16::new(ROWS).unwrap(),
            std::num::NonZeroU16::new(COLS).unwrap(),
            0,
        )));
        {
            let parser = parser.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    parser.lock().unwrap().process(&buf[..n]);
                }
            });
        }
        let tui = Tui {
            child,
            writer,
            parser,
            _dir: dir,
        };
        let newest = format!("commit number {:02}", commits - 1);
        tui.wait_for("the list", |t| t.find(&newest).is_some());
        // Let the start-up work (the file watcher's first refresh) settle.
        std::thread::sleep(Duration::from_secs(3));
        tui
    }

    fn rows(&self) -> Vec<String> {
        let parser = self.parser.lock().unwrap();
        parser.screen().rows(0, COLS).collect()
    }

    fn find(&self, needle: &str) -> Option<(u16, u16)> {
        self.rows().iter().enumerate().find_map(|(y, row)| {
            row.find(needle)
                .map(|x| (row[..x].chars().count() as u16, y as u16))
        })
    }

    /// `NN` of the `commit number NN` drawn on screen row `y`.
    fn commit_at(&self, y: u16) -> Option<String> {
        let rows = self.rows();
        let row = rows.get(y as usize)?;
        let at = row.find("commit number ")? + "commit number ".len();
        row.get(at..at + 2).map(str::to_string)
    }

    /// The short hash on the `SHA:` row of the commit details.
    fn shown_sha(&self) -> Option<String> {
        let rows = self.rows();
        rows.iter().find_map(|row| {
            let at = row.find("SHA: ")? + "SHA: ".len();
            row.get(at..at + 7).map(str::to_string)
        })
    }

    fn dump(&self) -> String {
        self.rows()
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{i:02}|{}\n", r.trim_end()))
            .collect()
    }

    fn wait_for(&self, what: &str, ready: impl Fn(&Tui) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}:\n{}",
                self.dump()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn send(&self, bytes: &[u8]) {
        self.writer.lock().unwrap().write_all(bytes).unwrap();
    }

    /// A press and its release in one write, as a quick tap arrives.
    fn click(&self, x: u16, y: u16) {
        let (x, y) = (x + 1, y + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
    }

    fn move_to(&self, x: u16, y: u16) {
        self.send(format!("\x1b[<35;{};{}M", x + 1, y + 1).as_bytes());
    }

    fn wheel_down(&self, x: u16, y: u16) {
        self.send(format!("\x1b[<65;{};{}M", x + 1, y + 1).as_bytes());
    }

    fn settle(&self) {
        std::thread::sleep(Duration::from_millis(600));
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn short_hash_of(repo_subject: &str, t: &Tui) -> String {
    // The hash column of the list row of that commit.
    let rows = t.rows();
    let row = rows
        .iter()
        .find(|r| r.contains(repo_subject))
        .unwrap_or_else(|| panic!("{repo_subject} not on screen:\n{}", t.dump()));
    row.split_whitespace()
        .find(|w| w.len() == 7 && w.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap()
        .to_string()
}

#[test]
fn a_quick_click_on_a_commit_opens_and_draws_its_detail() {
    let t = Tui::start(30);
    let hash = short_hash_of("commit number 25", &t);
    let (x, y) = t.find("commit number 25").unwrap();
    t.click(x, y);
    // The press opens the detail, the release comes in the same read: the
    // detail is drawn all the same, without waiting for another event.
    t.wait_for("the commit detail", |t| t.find("Commit Details").is_some());
    assert_eq!(t.shown_sha().as_deref(), Some(hash.as_str()));
}

#[test]
fn the_graph_above_a_commit_scrolls_and_takes_clicks() {
    let t = Tui::start(60);
    let hash_55 = short_hash_of("commit number 55", &t);
    let (x, y) = t.find("commit number 55").unwrap();
    t.click(x, y);
    t.wait_for("the commit detail", |t| t.find("Commit Details").is_some());
    let (_, details_y) = t.find("Commit Details").unwrap();

    // The wheel over the graph scrolls the graph; the commit shown stays.
    let first = t.commit_at(6).unwrap();
    t.move_to(40, 6);
    t.wheel_down(40, 6);
    t.wheel_down(40, 6);
    let expected: u32 = first.parse::<u32>().unwrap() - 6;
    t.wait_for("the graph to scroll", |t| {
        t.commit_at(6) == Some(format!("{expected:02}"))
    });
    t.settle();
    assert_eq!(t.shown_sha().as_deref(), Some(hash_55.as_str()));

    // Over the details, the wheel leaves the graph where it is.
    let graph: Vec<_> = (4..details_y).map(|y| t.commit_at(y)).collect();
    t.move_to(20, details_y + 6);
    t.wheel_down(20, details_y + 6);
    t.settle();
    let after: Vec<_> = (4..details_y).map(|y| t.commit_at(y)).collect();
    assert_eq!(graph, after);

    // A click on a commit of the graph shows that commit.
    let target = t.commit_at(10).unwrap();
    let hash = short_hash_of(&format!("commit number {target}"), &t);
    t.click(40, 10);
    t.wait_for("the clicked commit", |t| {
        t.shown_sha().as_deref() == Some(hash.as_str())
    });

    // `J` goes on from it, though the graph was scrolled.
    let older = format!("commit number {:02}", target.parse::<u32>().unwrap() - 1);
    let older_hash = short_hash_of(&older, &t);
    t.send(b"J");
    t.wait_for("the older commit", |t| {
        t.shown_sha().as_deref() == Some(older_hash.as_str())
    });
}

#[test]
fn a_click_on_the_graph_above_the_uncommitted_changes_opens_the_commit() {
    let t = Tui::start(30);
    let (x, y) = t.find("Uncommitted Changes").unwrap();
    t.click(x, y);
    t.wait_for("the uncommitted changes", |t| {
        t.find("Unstaged").is_some() && t.find("Commit Details").is_none()
    });
    let target = t.commit_at(8).unwrap();
    let hash = short_hash_of(&format!("commit number {target}"), &t);
    t.click(40, 8);
    t.wait_for("the commit detail", |t| {
        t.shown_sha().as_deref() == Some(hash.as_str())
    });
}
