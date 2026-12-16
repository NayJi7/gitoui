//! The mouse pointer over the borders of the resizable panel under the graph:
//! a resize arrow, set with OSC 22 (`ESC ] 22 ; name ESC \`, an empty name
//! gives the default pointer back).
//!
//! Only sent to terminals documented to take the CSS cursor names: Kitty
//! (0.31 and later), Ghostty and foot. The others get nothing: VTE (GNOME
//! Terminal, Ptyxis) and Alacritty do not support it, xterm and iTerm2 use
//! other names, and nothing promises that a terminal ignores a sequence it
//! does not know. Inside tmux the sequence does not reach the terminal.

use std::io::Write;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// Whatever the terminal shows by default.
    #[default]
    Default,
    /// Over the border between the graph and the panel.
    RowResize,
    /// Over the border between the panel's two columns.
    ColResize,
}

impl Shape {
    fn name(self) -> &'static str {
        match self {
            Shape::Default => "",
            Shape::RowResize => "ns-resize",
            Shape::ColResize => "ew-resize",
        }
    }
}

/// The OSC 22 sequence that sets `shape`.
pub fn sequence(shape: Shape) -> String {
    format!("\x1b]22;{}\x1b\\", shape.name())
}

fn supported_from(get: &impl Fn(&str) -> Option<String>) -> bool {
    let tmux = get("TMUX").is_some_and(|t| !t.is_empty())
        || get("TERM").is_some_and(|t| t.starts_with("tmux") || t.starts_with("screen"));
    if tmux {
        return false;
    }
    get("KITTY_WINDOW_ID").is_some()
        || get("GHOSTTY_RESOURCES_DIR").is_some()
        || get("TERM_PROGRAM").is_some_and(|tp| tp == "ghostty")
        || get("TERM")
            .is_some_and(|t| t == "xterm-kitty" || t == "xterm-ghostty" || t.starts_with("foot"))
}

/// True when the terminal takes the pointer shapes, read once.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| supported_from(&|key| std::env::var(key).ok()))
}

/// Sets the pointer, written straight to the terminal (not through a buffer
/// cell, whose width the escape would throw off). Does nothing on a terminal
/// that does not take it.
pub fn set(shape: Shape) {
    if !supported() {
        return;
    }
    let mut out = std::io::stdout();
    let _ = out.write_all(sequence(shape).as_bytes());
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn the_sequences_use_the_css_names() {
        assert_eq!(sequence(Shape::RowResize), "\x1b]22;ns-resize\x1b\\");
        assert_eq!(sequence(Shape::ColResize), "\x1b]22;ew-resize\x1b\\");
        assert_eq!(sequence(Shape::Default), "\x1b]22;\x1b\\");
    }

    #[test]
    fn only_kitty_ghostty_and_foot_get_them() {
        assert!(supported_from(&env(&[("KITTY_WINDOW_ID", "1")])));
        assert!(supported_from(&env(&[("TERM", "xterm-ghostty")])));
        assert!(supported_from(&env(&[("TERM_PROGRAM", "ghostty")])));
        assert!(supported_from(&env(&[("TERM", "foot")])));
        assert!(!supported_from(&env(&[("TERM", "xterm-256color")])));
        assert!(!supported_from(&env(&[("VTE_VERSION", "8000")])));
        assert!(!supported_from(&env(&[("TERM_PROGRAM", "iTerm.app")])));
        assert!(!supported_from(&env(&[
            ("KITTY_WINDOW_ID", "1"),
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
        ])));
    }
}
