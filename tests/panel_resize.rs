//! The panel under the graph (commit detail, uncommitted changes) resized
//! from the keyboard and with the mouse, in the real binary run in a
//! pseudo-terminal: the borders move and stop at their bounds. With
//! `panel_size = "fixed"` the size is kept in the config file for the next
//! launch; with `auto` (the default) it lasts until gitoui quits.
#![cfg(unix)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, CommandBuilder, PtySize};

const SHIFT_UP: &[u8] = b"\x1b[1;2A";
const SHIFT_DOWN: &[u8] = b"\x1b[1;2B";
const SHIFT_RIGHT: &[u8] = b"\x1b[1;2C";
const CTRL_H: &[u8] = b"\x08";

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

/// A repository of 30 commits, `commit number NN`, and a home of its own.
fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for i in 0..30 {
        std::fs::write(repo.join(format!("f{}", i % 5)), format!("{i}\n")).unwrap();
        git(&repo, &["add", "."]);
        git(
            &repo,
            &["commit", "-q", "-m", &format!("commit number {i:02}")],
        );
    }
    std::fs::write(repo.join("f0"), "not committed\n").unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    (dir, repo, home)
}

/// `[ui.detail] panel_size = "fixed"`: the size is saved for the next launch.
fn keep_panel_size(home: &Path) {
    let dir = home.join("config/gitoui");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[ui.detail]\npanel_size = \"fixed\"\n",
    )
    .unwrap();
}

fn config(home: &Path) -> String {
    std::fs::read_to_string(home.join("config/gitoui/config.toml")).unwrap_or_default()
}

struct Tui {
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    parser: Arc<Mutex<vt100::Parser>>,
    /// Every byte gitoui wrote, for the escapes the screen does not show.
    raw: Arc<Mutex<Vec<u8>>>,
    cols: u16,
}

impl Tui {
    fn start(repo: &Path, home: &Path, rows: u16, cols: u16) -> Tui {
        Self::start_in(repo, home, rows, cols, &[])
    }

    /// Like `start`, in a terminal that says it is the one `env` names.
    fn start_in(repo: &Path, home: &Path, rows: u16, cols: u16, env: &[(&str, &str)]) -> Tui {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("pty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_gitoui"));
        cmd.args(["--graph-renderer", "ascii", "--no-update-check"]);
        cmd.cwd(repo);
        // Nothing of the real user's config or cache is read or written.
        cmd.env("HOME", home);
        cmd.env("XDG_CONFIG_HOME", home.join("config"));
        cmd.env("XDG_CACHE_HOME", home.join("cache"));
        cmd.env("TERM", "xterm-256color");
        // The terminal the tests run in does not leak in.
        for key in [
            "KITTY_WINDOW_ID",
            "GHOSTTY_RESOURCES_DIR",
            "TERM_PROGRAM",
            "TMUX",
            "VTE_VERSION",
        ] {
            cmd.env_remove(key);
        }
        for (key, value) in env {
            cmd.env(key, value);
        }
        let child = pair.slave.spawn_command(cmd).expect("spawn gitoui");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("reader");
        let writer = Arc::new(Mutex::new(pair.master.take_writer().expect("writer")));
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            std::num::NonZeroU16::new(rows).unwrap(),
            std::num::NonZeroU16::new(cols).unwrap(),
            0,
        )));
        let raw = Arc::new(Mutex::new(Vec::new()));
        {
            let parser = parser.clone();
            let raw = raw.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    parser.lock().unwrap().process(&buf[..n]);
                    raw.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            });
        }
        let tui = Tui {
            child,
            writer,
            parser,
            raw,
            cols,
        };
        tui.wait_for("the list", |t| t.find("commit number 28").is_some());
        // Let the start-up work (the file watcher's first refresh) settle.
        std::thread::sleep(Duration::from_secs(3));
        tui
    }

    fn rows(&self) -> Vec<String> {
        let parser = self.parser.lock().unwrap();
        parser.screen().rows(0, self.cols).collect()
    }

    fn find(&self, needle: &str) -> Option<(u16, u16)> {
        self.rows().iter().enumerate().find_map(|(y, row)| {
            row.find(needle)
                .map(|x| (row[..x].chars().count() as u16, y as u16))
        })
    }

    /// The row of the line between the graph and the panel, and the column
    /// of the line between the panel's two columns (they meet on `┌`).
    fn borders(&self) -> Option<(u16, u16)> {
        self.rows().iter().enumerate().find_map(|(y, row)| {
            if !row.starts_with('─') {
                return None;
            }
            row.find('┌')
                .map(|x| (y as u16, row[..x].chars().count() as u16))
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

    /// The mouse moved to (`x`, `y`), no button down.
    fn hover(&self, x: u16, y: u16) {
        self.send(format!("\x1b[<35;{};{}M", x + 1, y + 1).as_bytes());
    }

    /// The pointer shapes gitoui asked for (OSC 22), in order.
    fn pointer_shapes(&self) -> Vec<String> {
        let raw = String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned();
        raw.split("\x1b]22;")
            .skip(1)
            .map(|rest| rest.split('\x1b').next().unwrap_or("").to_string())
            .collect()
    }

    fn click(&self, x: u16, y: u16) {
        let (x, y) = (x + 1, y + 1);
        self.send(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").as_bytes());
    }

    /// The left button down on (`x0`, `y0`), moved to (`x1`, `y1`), up there.
    /// `ctrl` holds Ctrl down, as a text selection does.
    fn drag(&self, (x0, y0): (u16, u16), (x1, y1): (u16, u16), ctrl: bool) {
        let (down, moved) = if ctrl { (16, 48) } else { (0, 32) };
        self.send(
            format!(
                "\x1b[<{down};{};{}M\x1b[<{moved};{};{}M\x1b[<{down};{};{}m",
                x0 + 1,
                y0 + 1,
                x1 + 1,
                y1 + 1,
                x1 + 1,
                y1 + 1
            )
            .as_bytes(),
        );
    }

    fn open_detail(&self) {
        let (x, y) = self.find("commit number 28").unwrap();
        self.click(x, y);
        self.wait_for("the commit detail", |t| {
            t.find("Commit Details").is_some() && t.borders().is_some()
        });
    }

    fn quit(mut self) {
        self.send(b"q");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("gitoui did not quit:\n{}", self.dump());
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_keys_resize_the_panel_and_the_size_is_kept() {
    let (_dir, repo, home) = setup();
    keep_panel_size(&home);
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    let (top, middle) = t.borders().unwrap();

    // Three rows taller, then one shorter with the other key.
    t.send(SHIFT_UP);
    t.send(SHIFT_UP);
    t.send(SHIFT_UP);
    t.wait_for("a taller panel", |t| t.borders() == Some((top - 3, middle)));
    t.send(b"\x0a");
    t.wait_for("one row shorter", |t| {
        t.borders() == Some((top - 2, middle))
    });
    // A count repeats the move.
    t.send(b"2");
    t.send(SHIFT_RIGHT);
    t.wait_for("a wider left column", |t| {
        t.borders() == Some((top - 2, middle + 2))
    });
    t.send(CTRL_H);
    t.wait_for("one column back", |t| {
        t.borders() == Some((top - 2, middle + 1))
    });

    // Only the sizes are written: not the renderer given on the command line.
    let saved = config(&home);
    assert!(saved.contains("height_permille"), "{saved}");
    assert!(saved.contains("left_width_permille"), "{saved}");
    assert!(!saved.contains("graph_renderer"), "{saved}");
    t.quit();

    // The next launch draws the panel at the same size.
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    assert_eq!(t.borders(), Some((top - 2, middle + 1)), "{}", t.dump());

    // The uncommitted changes share it.
    t.send(b"\x1b");
    t.wait_for("the list", |t| {
        t.find("Commit Details").is_none() && t.find("Uncommitted Changes").is_some()
    });
    let (x, y) = t.find("Uncommitted Changes").unwrap();
    t.click(x, y);
    t.wait_for("the uncommitted changes", |t| {
        t.find("Uncommitted Details").is_some()
    });
    assert_eq!(t.borders(), Some((top - 2, middle + 1)), "{}", t.dump());

    // `=` gives back the automatic size, and takes the sizes out of the file.
    t.send(b"=");
    t.wait_for("the automatic size", |t| {
        t.borders().map(|b| b.0) == Some(top)
    });
    let saved = config(&home);
    assert!(!saved.contains("permille"), "{saved}");
}

#[test]
fn a_border_stops_at_its_bound() {
    let (_dir, repo, home) = setup();
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    let (_, middle) = t.borders().unwrap();
    // The view is rows 2-37: the graph keeps its 2 header rows and 3 commits.
    t.send(b"99");
    t.send(SHIFT_UP);
    t.wait_for("the tallest panel", |t| t.borders() == Some((7, middle)));
    // The panel keeps 7 rows.
    t.send(b"99");
    t.send(SHIFT_DOWN);
    t.wait_for("the shortest panel", |t| t.borders() == Some((31, middle)));
    assert!(t.find("Commit Details").is_some(), "{}", t.dump());
}

#[test]
fn a_drag_moves_the_borders_and_a_ctrl_drag_does_not() {
    let (_dir, repo, home) = setup();
    keep_panel_size(&home);
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    let (top, middle) = t.borders().unwrap();

    t.drag((30, top), (30, top - 6), false);
    t.wait_for("the moved top border", |t| {
        t.borders() == Some((top - 6, middle))
    });
    t.drag((middle, top + 4), (middle - 20, top + 4), false);
    t.wait_for("the moved middle border", |t| {
        t.borders() == Some((top - 6, middle - 20))
    });
    // Saved when the button came up.
    t.wait_for("the saved size", |_| {
        config(&home).contains("left_width_permille")
    });

    // Ctrl + drag selects text: the border stays.
    t.drag((30, top - 6), (30, top - 10), true);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(t.borders(), Some((top - 6, middle - 20)), "{}", t.dump());
}

#[test]
fn a_small_terminal_keeps_the_automatic_layout() {
    let (_dir, repo, home) = setup();
    let t = Tui::start(&repo, &home, 14, 60);
    t.open_detail();
    let before = t.borders();
    t.send(SHIFT_UP);
    t.wait_for("the warning", |t| t.find("too small").is_some());
    assert_eq!(t.borders(), before);
    assert!(!config(&home).contains("permille"));
}

#[test]
fn by_default_a_resize_lasts_until_gitoui_quits() {
    let (_dir, repo, home) = setup();
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    let (top, middle) = t.borders().unwrap();
    t.send(SHIFT_UP);
    t.send(SHIFT_UP);
    t.wait_for("a taller panel", |t| t.borders() == Some((top - 2, middle)));

    // A change in the work tree reloads the view: the size stays.
    std::fs::write(repo.join("f1"), "changed\n").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(t.borders(), Some((top - 2, middle)), "{}", t.dump());
    assert!(!config(&home).contains("permille"), "{}", config(&home));
    t.quit();

    // The next launch starts at the automatic size.
    let t = Tui::start(&repo, &home, 40, 120);
    t.open_detail();
    assert_eq!(t.borders(), Some((top, middle)), "{}", t.dump());
}

#[test]
fn the_pointer_turns_into_a_resize_arrow_over_a_border() {
    let (_dir, repo, home) = setup();
    let t = Tui::start_in(&repo, &home, 40, 120, &[("KITTY_WINDOW_ID", "1")]);
    t.open_detail();
    let (top, middle) = t.borders().unwrap();
    t.hover(30, top);
    t.wait_for("the row resize arrow", |t| {
        t.pointer_shapes().last().map(String::as_str) == Some("ns-resize")
    });
    t.hover(middle, top + 4);
    t.wait_for("the column resize arrow", |t| {
        t.pointer_shapes().last().map(String::as_str) == Some("ew-resize")
    });
    t.hover(30, top + 4);
    t.wait_for("the default pointer", |t| {
        t.pointer_shapes().last().map(String::as_str) == Some("")
    });
    // Only when the shape changes.
    let sent = t.pointer_shapes().len();
    t.hover(31, top + 5);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(t.pointer_shapes().len(), sent);
}

#[test]
fn a_terminal_without_pointer_shapes_gets_none() {
    let (_dir, repo, home) = setup();
    let t = Tui::start_in(&repo, &home, 40, 120, &[("VTE_VERSION", "8000")]);
    t.open_detail();
    let (top, middle) = t.borders().unwrap();
    t.hover(30, top);
    t.hover(middle, top + 4);
    std::thread::sleep(Duration::from_millis(500));
    assert!(t.pointer_shapes().is_empty(), "{:?}", t.pointer_shapes());
}

#[test]
fn right_and_left_walk_from_the_uncommitted_changes_to_the_commits() {
    let (_dir, repo, home) = setup();
    let t = Tui::start(&repo, &home, 40, 120);
    let (x, y) = t.find("Uncommitted Changes").unwrap();
    t.click(x, y);
    t.wait_for("the uncommitted changes", |t| {
        t.find("Uncommitted Details").is_some()
    });
    // Right: the commit below, the latest one.
    t.send(b"\x1b[C");
    t.wait_for("the latest commit", |t| {
        t.find("Message: commit number 29").is_some()
    });
    // Right again walks on, left comes back up to the uncommitted changes.
    t.send(b"\x1b[C");
    t.wait_for("the commit before", |t| {
        t.find("Message: commit number 28").is_some()
    });
    t.send(b"\x1b[D");
    t.wait_for("the latest commit again", |t| {
        t.find("Message: commit number 29").is_some()
    });
    t.send(b"\x1b[D");
    t.wait_for("the uncommitted changes again", |t| {
        t.find("Uncommitted Details").is_some()
    });
}

#[test]
fn the_uncommitted_changes_preview_the_diff_like_a_commit() {
    let (_dir, repo, home) = setup();
    let t = Tui::start(&repo, &home, 40, 120);
    let (x, y) = t.find("Uncommitted Changes").unwrap();
    t.click(x, y);
    // The right half shows the diff of the selected file, f0.
    t.wait_for("the diff preview", |t| {
        t.find("Diff · f0").is_some() && t.find("not committed").is_some()
    });
    // Tab: the git actions, and back.
    t.send(b"\t");
    t.wait_for("the git actions", |t| {
        t.find("Git Actions").is_some() && t.find("Diff · f0").is_none()
    });
    t.send(b"\t");
    t.wait_for("the diff again", |t| t.find("Diff · f0").is_some());
}
