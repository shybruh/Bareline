//! What was saved while a game was open.

use bareline_capture::game::Window;
use std::time::{Duration, Instant};

/// Some games close their window only to open another one.
const SURE: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq)]
pub struct Session {
    path: String,
    handle: isize,
    gone: Option<Instant>,
    pub name: String,
    pub clips: u32,
}

#[derive(Default)]
pub struct Sessions(Vec<Session>);

impl Sessions {
    /// A game is there, or has a new window.
    pub fn enter(&mut self, game: &Window, name: &str) {
        match self.0.iter_mut().find(|s| s.path == game.path) {
            Some(s) => (s.handle, s.gone) = (game.handle, None),
            None => self.0.push(Session { path: game.path.clone(), handle: game.handle, gone: None, name: name.into(), clips: 0 }),
        }
    }

    pub fn saved(&mut self, path: &str) {
        if let Some(s) = self.0.iter_mut().find(|s| s.path == path) {
            s.clips += 1;
        }
    }

    /// Takes out those whose game was closed.
    pub fn over(&mut self, now: Instant, open: impl Fn(isize) -> bool) -> Vec<Session> {
        self.0
            .extract_if(.., |s| {
                if open(s.handle) {
                    s.gone = None;
                }
                !open(s.handle) && now - *s.gone.get_or_insert(now) >= SURE
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_once_the_game_stays_closed() {
        let window = |handle| Window { handle, title: "Game".into(), path: r"C:\game.exe".into() };
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut all = Sessions::default();
        all.enter(&window(1), "Game");
        all.saved(r"C:\game.exe");
        all.saved(r"C:\other.exe");
        assert!(all.over(at(0), |h| h == 1).is_empty());
        // It opens another window, which goes on with the same session.
        assert!(all.over(at(1), |_| false).is_empty());
        all.enter(&window(2), "Game");
        assert!(all.over(at(9), |h| h == 2).is_empty());
        all.saved(r"C:\game.exe");
        assert!(all.over(at(10), |_| false).is_empty());
        let done = all.over(at(13), |_| false);
        assert_eq!((done.len(), done[0].clips), (1, 2));
        assert!(all.over(at(20), |_| false).is_empty());
    }
}
