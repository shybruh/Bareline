//! Kills in Counter-Strike 2, from the "game state integration" the game has
//! for this. It sends its state here over HTTP, and nothing touches the game.

use bareline_audio::win::registry::{Key, HKEY_CURRENT_USER};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use windows::Win32::System::Com::CoCreateGuid;

const PORT: u16 = 31763;
const FILE: &str = "gamestate_integration_bareline.cfg";
const CFG: &str = r"steamapps\common\Counter-Strike Global Offensive\game\csgo\cfg";

/// What the game has to send along, or None while this is off.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);
static LISTENING: Mutex<bool> = Mutex::new(false);

/// Every folder Steam keeps games in.
fn libraries(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|l| {
            let mut words = l.split('"').skip(1).step_by(2);
            (words.next()? == "path").then(|| words.next())?.map(|p| PathBuf::from(p.replace(r"\\", r"\")))
        })
        .collect()
}

pub fn steam_libraries() -> Vec<PathBuf> {
    let Some(steam) = Key::read(HKEY_CURRENT_USER, r"Software\Valve\Steam").ok().and_then(|k| k.text("SteamPath")) else { return Vec::new() };
    let steam = PathBuf::from(steam);
    let list = std::fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
    libraries(&list).into_iter().chain([steam]).collect()
}

fn game_folder() -> Option<PathBuf> {
    steam_libraries().into_iter().map(|l| l.join(CFG)).find(|p| p.is_dir())
}

fn config(token: &str) -> String {
    format!(
        r#""Bareline"
{{
    "uri" "http://127.0.0.1:{PORT}"
    "timeout" "1.0"
    "buffer" "0.0"
    "throttle" "0.0"
    "heartbeat" "10.0"
    "auth"
    {{
        "token" "{token}"
    }}
    "data"
    {{
        "provider" "1"
        "player_id" "1"
        "player_match_stats" "1"
    }}
}}
"#
    )
}

/// Asks the game to send its state here. It reads the file when it starts.
/// `heard` is called on every message that is really from the game, with the
/// number of new kills.
pub fn turn_on(heard: impl Fn(u32) + Send + 'static) -> Result<(), String> {
    let folder = game_folder().ok_or("Counter-Strike 2 isn't installed")?;
    let mut on = LISTENING.lock().unwrap();
    if !*on {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).map_err(|e| format!("Can't listen for kills: {e}"))?;
        listen(port, heard);
        *on = true;
    }
    drop(on);
    let file = folder.join(FILE);
    let token = match token_in(&file) {
        // A game that is already running knows this one.
        Some(t) => t,
        None => {
            let id = unsafe { CoCreateGuid() }.map_err(|e| e.message())?;
            let token = format!("{:032x}", id.to_u128());
            std::fs::write(&file, config(&token)).map_err(|e| format!("Can't write to the game's folder: {e}"))?;
            token
        }
    };
    *TOKEN.lock().unwrap() = Some(token);
    Ok(())
}

pub fn turn_off() {
    *TOKEN.lock().unwrap() = None;
    if let Some(folder) = game_folder() {
        let _ = std::fs::remove_file(folder.join(FILE));
    }
}

/// None unless the file is just how we would write it now.
fn token_in(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let token = text.split("\"token\" \"").nth(1)?.split('"').next()?;
    (token.len() == 32 && config(token) == text).then(|| token.to_owned())
}

/// Counts the user's own kills.
#[derive(Default)]
struct Counter {
    kills: Option<u64>,
}

impl Counter {
    /// How many kills are new.
    fn feed(&mut self, v: &Value) -> u32 {
        let player = &v["player"];
        let me = v["provider"]["steamid"].as_str();
        // While dead, this is about whoever is being watched.
        if me.is_none() || player["steamid"].as_str() != me {
            return 0;
        }
        let Some(kills) = player["match_stats"]["kills"].as_i64() else {
            // In the menu, so the next match starts from zero.
            self.kills = None;
            return 0;
        };
        // Below zero after killing a teammate.
        let kills = kills.max(0) as u64;
        // The first message may come in the middle of a match.
        let before = self.kills.replace(kills).unwrap_or(kills);
        // More than a whole team at once is a reconnect, not kills.
        Some(kills.saturating_sub(before)).filter(|n| *n <= 5).unwrap_or(0) as u32
    }
}

fn listen(listener: TcpListener, heard: impl Fn(u32) + Send + 'static) {
    thread::spawn(move || {
        let mut counter = Counter::default();
        for stream in listener.incoming().flatten() {
            let Ok(body) = receive(stream) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&body) else { continue };
            // Web pages can send things here too, but don't know the token.
            let ours = TOKEN.lock().unwrap().as_deref().is_some_and(|t| v["auth"]["token"].as_str() == Some(t));
            if ours {
                heard(counter.feed(&v));
            }
        }
    });
}

fn receive(stream: TcpStream) -> io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut from = BufReader::new((&stream).take(256 << 10));
    let mut len = 0;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse().unwrap_or(0);
            }
        }
    }
    if len > 200 << 10 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    (&stream).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    Ok(body)
}

/// This long without a kill and it is over.
const QUIET: i64 = 10 * SECOND;
/// Longer than this gets split, so it still fits in memory.
const LONGEST: i64 = 40 * SECOND;
const SECOND: i64 = bareline_capture::SECOND;
/// How much of a clip comes before the first kill and after the last.
pub const BEFORE: i64 = 6 * SECOND;
pub const AFTER: i64 = 4 * SECOND;
/// Seconds of recording that all this needs.
pub const KEEP: u32 = 62;

/// Kills that belong in one clip, once it is clear that there are no more.
pub fn finished(kills: &mut Vec<i64>, now: i64, closing: bool) -> Option<Vec<i64>> {
    let (first, last) = (*kills.first()?, *kills.last()?);
    let (long, quiet) = (now - first, now - last);
    let done = closing || quiet >= QUIET || (long >= LONGEST && quiet >= AFTER) || long >= LONGEST + QUIET;
    done.then(|| std::mem::take(kills))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    fn state(player: &str, kills: Option<i64>) -> Value {
        let stats = kills.map_or(json!(null), |k| json!({ "kills": k }));
        json!({ "provider": { "steamid": "1" }, "player": { "steamid": player, "match_stats": stats }, "auth": { "token": "secret" } })
    }

    #[test]
    fn counts_only_own_new_kills() {
        let mut c = Counter::default();
        let mut feed = |p, k| c.feed(&state(p, k));
        // Joined with 7 already.
        assert_eq!((feed("1", Some(7)), feed("1", Some(7)), feed("1", Some(8))), (0, 0, 1));
        // Dead and watching someone with more kills, then back.
        assert_eq!((feed("2", Some(20)), feed("2", Some(21)), feed("1", Some(8)), feed("1", Some(10))), (0, 0, 0, 2));
        // A new match.
        assert_eq!((feed("1", None), feed("1", Some(0)), feed("1", Some(1))), (0, 0, 1));
        // A teammate, then two enemies.
        assert_eq!((feed("1", Some(0)), feed("1", Some(-1)), feed("1", Some(1))), (0, 0, 1));
        assert_eq!(c.feed(&json!({})), 0);
    }

    #[test]
    fn groups_kills() {
        let s = |v: &[i64]| v.iter().map(|x| x * SECOND).collect::<Vec<_>>();
        let mut k = s(&[1, 4, 9]);
        assert_eq!(finished(&mut k, 18 * SECOND, false), None);
        assert_eq!(finished(&mut k, 19 * SECOND, false), Some(s(&[1, 4, 9])));
        assert!(k.is_empty() && finished(&mut k, 99 * SECOND, true).is_none());
        // Deathmatch never stops, but clips do.
        let mut k: Vec<i64> = s(&(0..46).collect::<Vec<_>>());
        assert_eq!(finished(&mut k, 46 * SECOND, false), None);
        assert!(finished(&mut k, 50 * SECOND, false).is_some());
        assert!(finished(&mut s(&[5]), 6 * SECOND, true).is_some());
    }

    #[test]
    fn keeps_the_token_only_while_the_file_is_ours() {
        let file = std::env::temp_dir().join(format!("bareline-cs2-{}.cfg", std::process::id()));
        let token = "0123456789abcdef0123456789abcdef";
        std::fs::write(&file, config(token)).unwrap();
        assert_eq!(token_in(&file).as_deref(), Some(token));
        std::fs::write(&file, config(token).replace("31763", "1")).unwrap();
        assert_eq!(token_in(&file), None);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(token_in(&file), None);
    }

    #[test]
    fn finds_steam_libraries() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"J:\\\\SteamLibrary\"\n\t}\n}";
        assert_eq!(libraries(vdf), [PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"J:\SteamLibrary")]);
    }

    #[test]
    fn hears_the_game_but_not_strangers() {
        let (tx, rx) = mpsc::channel();
        *TOKEN.lock().unwrap() = Some("secret".into());
        // Not our usual port, which an open Bareline already has.
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = port.local_addr().unwrap();
        listen(port, move |n| tx.send(n).unwrap());
        let send = |body: &str| {
            let mut s = TcpStream::connect(at).unwrap();
            // In two pieces, as networks do.
            write!(s, "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\ncontent-length: {}\r\n\r\n", body.len()).unwrap();
            s.flush().unwrap();
            thread::sleep(Duration::from_millis(20));
            s.write_all(body.as_bytes()).unwrap();
            let mut answer = String::new();
            s.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 200 OK"));
        };
        send(&state("1", Some(3)).to_string());
        send(&state("1", Some(9)).to_string().replace("secret", "guess"));
        send("not json");
        send(&state("1", Some(5)).to_string());
        assert_eq!((rx.recv().unwrap(), rx.recv().unwrap()), (0, 2));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }
}
