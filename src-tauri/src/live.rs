//! Games that tell other apps on this PC what happens, while they run:
//! kills in League of Legends and goals in Rocket League.

use crate::kills::steam_libraries;
use bareline_audio::win::registry::{Key, HKEY_CURRENT_USER};
use serde_json::{Deserializer, Value};
use std::ffi::c_void;
use std::io::{BufReader, ErrorKind, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::{w, Error, Owned, Result, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    League,
    RocketLeague,
}

pub enum News {
    /// The game answered for the first time.
    Connected,
    /// This many new kills or goals of the user.
    Scored(u32),
}

/// Listens to a game until it is dropped.
pub struct Feed {
    pub source: Source,
    stop: Arc<AtomicBool>,
}

impl Feed {
    pub fn start(source: Source, tell: impl Fn(News) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ended = stop.clone();
        thread::spawn(move || match source {
            Source::League => league(LEAGUE, &ended, tell),
            Source::RocketLeague => {
                let port = settings_files().iter().find_map(|f| port_in(&std::fs::read_to_string(f).ok()?)).unwrap_or(PORT);
                rocket_league(port, &my_ids(), &ended, tell)
            }
        });
        Self { source, stop }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

// League of Legends

const LEAGUE: u16 = 2999;

/// Asks the game on this PC. Its certificate is signed by Riot, which Windows
/// doesn't know, so that isn't checked. Nothing leaves this PC.
struct Https {
    server: Owned<Handle>,
    // Closed last.
    _session: Owned<Handle>,
}

/// Closes a WinHTTP handle.
struct Handle(*mut c_void);

impl windows::core::Free for Handle {
    unsafe fn free(&mut self) {
        let _ = WinHttpCloseHandle(self.0);
    }
}

fn opened(handle: *mut c_void) -> Result<Owned<Handle>> {
    if handle.is_null() {
        return Err(Error::from_thread());
    }
    Ok(unsafe { Owned::new(Handle(handle)) })
}

impl Https {
    fn new(port: u16) -> Result<Self> {
        unsafe {
            let session = opened(WinHttpOpen(w!("Bareline"), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(session.0, 1000, 1000, 2000, 2000)?;
            let server = opened(WinHttpConnect(session.0, w!("127.0.0.1"), port, 0))?;
            Ok(Self { server, _session: session })
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        unsafe {
            let path = HSTRING::from(path);
            let request =
                opened(WinHttpOpenRequest(self.server.0, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            let ignore = SECURITY_FLAG_IGNORE_UNKNOWN_CA
                | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
                | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
                | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_SECURITY_FLAGS, Some(&ignore.to_ne_bytes()))?;
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
            let (mut body, mut part) = (Vec::new(), vec![0u8; 16 << 10]);
            loop {
                let mut n = 0;
                WinHttpReadData(request.0, part.as_mut_ptr() as _, part.len() as u32, &mut n)?;
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&part[..n as usize]);
                if body.len() > 8 << 20 {
                    break;
                }
            }
            Ok(serde_json::from_slice(&body).unwrap_or(Value::Null))
        }
    }
}

/// The part of a name before its "#", which is all that events have.
fn short(name: &str) -> &str {
    name.rsplit_once('#').map_or(name, |n| n.0)
}

/// Counts the user's own kills in League of Legends.
#[derive(Default)]
struct Kills {
    /// Events that were looked at.
    seen: Option<usize>,
}

impl Kills {
    /// The game sends everything since its start.
    fn feed(&mut self, me: &str, events: &[Value]) -> u32 {
        let before = match self.seen.replace(events.len()) {
            // Bareline was opened in the middle of a game.
            None => events.len(),
            // Another game.
            Some(n) if n > events.len() => 0,
            Some(n) => n,
        };
        let mine = |e: &&Value| e["EventName"] == "ChampionKill" && e["KillerName"].as_str().is_some_and(|k| short(k) == short(me));
        events[before..].iter().filter(mine).count() as u32
    }
}

fn league(port: u16, stop: &AtomicBool, tell: impl Fn(News)) {
    let Ok(game) = Https::new(port) else { return };
    let (mut kills, mut me) = (Kills::default(), None);
    while !stop.load(Relaxed) {
        if me.is_none() {
            // Not there while loading, or when watching someone else's game.
            me = game.get("/liveclientdata/activeplayername").ok().and_then(|v| v.as_str().filter(|n| !n.is_empty()).map(str::to_owned));
            if me.is_some() {
                tell(News::Connected);
            }
        }
        if let Some(me) = &me {
            if let Some(events) = game.get("/liveclientdata/eventdata").ok().as_ref().and_then(|v| v["Events"].as_array()) {
                let new = kills.feed(me, events);
                if new > 0 {
                    tell(News::Scored(new));
                }
            }
        }
        thread::sleep(Duration::from_millis(if me.is_some() { 500 } else { 2000 }));
    }
}

// Rocket League

const PORT: u16 = 49123;
const SECTION: &str = "[TAGame.MatchStatsExporter_TA]";
const RATE: &str = "PacketSendRate";
/// Messages per second. An odd number, to know that it was us.
const OURS: &str = "12";

/// Where the game keeps the settings for this: the user's own, and those that
/// came with the game.
fn settings_files() -> Vec<PathBuf> {
    let documents = Key::read(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .ok()
        .and_then(|k| k.text("Personal"))
        .map(|p| match (p.strip_prefix("%USERPROFILE%"), std::env::var("USERPROFILE")) {
            (Some(rest), Ok(home)) => PathBuf::from(home + rest),
            _ => PathBuf::from(p),
        });
    let steam = steam_libraries().into_iter().map(|l| l.join(r"steamapps\common\rocketleague"));
    let own = documents.map(|d| d.join(r"My Games\Rocket League"));
    let epic = std::env::var("ProgramData").map(|p| epic_folders(&Path::new(&p).join(r"Epic\EpicGamesLauncher\Data\Manifests")));
    own.into_iter()
        .chain(steam)
        .chain(epic.unwrap_or_default())
        .flat_map(|f| ["TAStatsAPI.ini", "DefaultStatsAPI.ini"].map(|n| f.join(r"TAGame\Config").join(n)))
        .filter(|f| f.is_file())
        .collect()
}

/// Rocket League's folder, from the list the Epic launcher keeps.
fn epic_folders(list: &Path) -> Vec<PathBuf> {
    let items = std::fs::read_dir(list).into_iter().flatten().flatten().filter_map(|f| std::fs::read(f.path()).ok());
    items
        .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v["AppName"] == "Sugar" || v["DisplayName"] == "Rocket League")
        .filter_map(|v| v["InstallLocation"].as_str().map(PathBuf::from))
        .collect()
}

/// A setting in our section.
fn setting<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let ours = text.lines().map(str::trim).skip_while(|l| !l.eq_ignore_ascii_case(SECTION)).skip(1).take_while(|l| !l.starts_with('['));
    ours.filter_map(|l| l.split_once('=')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// Leaves everything else in the file as it was.
fn with_setting(text: &str, name: &str, value: &str) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = format!("{name}={value}");
    match lines.iter().position(|l| l.trim().eq_ignore_ascii_case(SECTION)) {
        Some(s) => {
            let own = lines[s + 1..].iter().take_while(|l| !l.trim().starts_with('[')).count();
            let old = (s + 1..s + 1 + own).find(|&i| lines[i].split_once('=').is_some_and(|(n, _)| n.trim().eq_ignore_ascii_case(name)));
            match old {
                Some(i) => lines[i] = line,
                None => lines.insert(s + 1, line),
            }
        }
        None => lines.extend([SECTION.to_owned(), line]),
    }
    lines.join(end) + end
}

fn is_on(text: &str) -> bool {
    setting(text, RATE).and_then(|v| v.parse::<f32>().ok()).is_some_and(|v| v > 0.0)
}

fn port_in(text: &str) -> Option<u16> {
    setting(text, "Port")?.parse().ok().filter(|p| *p > 0)
}

fn switched(text: &str, on: bool) -> String {
    let mut text = text.to_owned();
    if on && !is_on(&text) {
        text = with_setting(&text, RATE, OURS);
    }
    if on && setting(&text, "Port").is_some() && port_in(&text).is_none() {
        text = with_setting(&text, "Port", &PORT.to_string());
    }
    // Another app may need it, so only what we changed goes back.
    if !on && setting(&text, RATE) == Some(OURS) {
        text = with_setting(&text, RATE, "0");
    }
    text
}

/// Asks Rocket League to tell what happens, or to stop. It reads this when it
/// starts.
pub fn switch_rocket_league(on: bool) -> std::result::Result<(), String> {
    let files = settings_files();
    if on && files.is_empty() {
        return Err("Rocket League isn't installed".into());
    }
    for file in files {
        let old = std::fs::read_to_string(&file).map_err(|e| format!("Can't read the game's settings: {e}"))?;
        let new = switched(&old, on);
        if new != old {
            std::fs::write(&file, new).map_err(|e| format!("Can't change the game's settings: {e}"))?;
        }
    }
    Ok(())
}

/// How the game would call the accounts used on this PC.
fn my_ids() -> Vec<String> {
    let steam = Key::read(HKEY_CURRENT_USER, r"Software\Valve\Steam\ActiveProcess").ok().and_then(|k| k.get("ActiveUser")?.as_number());
    let steam = steam.filter(|n| *n > 0).map(|n| format!("Steam|{}|", 76_561_197_960_265_728 + n as u64));
    let saved = std::env::var("LOCALAPPDATA").map(|p| Path::new(&p).join(r"EpicGamesLauncher\Saved\Data")).unwrap_or_default();
    let names = std::fs::read_dir(saved).into_iter().flatten().flatten().filter_map(|f| f.file_name().into_string().ok());
    let epic = names.filter_map(|n| {
        let id = n.strip_suffix(".dat")?;
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("Epic|{id}|"))
    });
    steam.into_iter().chain(epic).collect()
}

/// Counts the user's own goals in Rocket League.
#[derive(Default)]
struct Goals {
    /// Of which match, and how many.
    before: Option<(String, u64)>,
}

impl Goals {
    fn feed(&mut self, ids: &[String], message: &Value) -> u32 {
        // Some versions of the game send text in text.
        let inner = message["Data"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
        let data = inner.as_ref().unwrap_or(&message["Data"]);
        if message["Event"] == "MatchDestroyed" {
            self.before = None;
        }
        if message["Event"] != "UpdateState" {
            return 0;
        }
        let mine = |p: &&Value| p["PrimaryId"].as_str().is_some_and(|id| ids.iter().any(|i| id.get(..i.len()).is_some_and(|s| s.eq_ignore_ascii_case(i))));
        let Some(goals) = data["Players"].as_array().and_then(|p| p.iter().find(mine)?["Goals"].as_u64()) else { return 0 };
        let game = data["MatchGuid"].as_str().unwrap_or_default().to_owned();
        match self.before.replace((game.clone(), goals)) {
            Some((before, n)) if before == game => goals.saturating_sub(n) as u32,
            // The first message may come in the middle of a match.
            _ => 0,
        }
    }
}

/// Waits for more instead of failing, until it is time to stop.
struct Patient<'a>(TcpStream, &'a AtomicBool);

impl Read for Patient<'_> {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.1.load(Relaxed) {
                return Ok(0);
            }
            match self.0.read(to) {
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                r => return r,
            }
        }
    }
}

fn rocket_league(port: u16, ids: &[String], stop: &AtomicBool, tell: impl Fn(News)) {
    let (mut goals, mut told) = (Goals::default(), false);
    while !stop.load(Relaxed) {
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&at, Duration::from_secs(1)).and_then(|s| {
            s.set_read_timeout(Some(Duration::from_millis(500)))?;
            Ok(s)
        });
        if let Ok(stream) = stream {
            let messages = Deserializer::from_reader(BufReader::new(Patient(stream, stop))).into_iter::<Value>();
            for m in messages.map_while(std::result::Result::ok) {
                if !std::mem::replace(&mut told, true) {
                    tell(News::Connected);
                }
                let new = goals.feed(ids, &m);
                if new > 0 {
                    tell(News::Scored(new));
                }
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn kill(killer: &str) -> Value {
        json!({ "EventName": "ChampionKill", "KillerName": killer, "VictimName": "Me", "Assisters": ["Me"] })
    }

    #[test]
    fn counts_own_kills_in_league() {
        let (start, me, other) = (json!({ "EventName": "GameStart" }), kill("Me"), kill("Other"));
        let turret = json!({ "EventName": "TurretKilled", "KillerName": "Me" });
        let mut k = Kills::default();
        let mut feed = |e: &[&Value]| k.feed("Me#EUW", &e.iter().map(|v| (*v).clone()).collect::<Vec<_>>());
        // Opened after one kill.
        assert_eq!((feed(&[&start, &me]), feed(&[&start, &me])), (0, 0));
        assert_eq!((feed(&[&start, &me, &other, &turret]), feed(&[&start, &me, &other, &turret, &me, &me])), (0, 2));
        // The next game.
        assert_eq!((feed(&[&start]), feed(&[&start, &me])), (0, 1));
        assert_eq!(Kills::default().feed("Me", &[]), 0);
        assert_eq!((short("A#B#1"), short("Me")), ("A#B", "Me"));
    }

    fn state(game: &str, goals: u64) -> Value {
        json!({ "Event": "UpdateState", "Data": { "MatchGuid": game, "Players": [
            { "Name": "Me", "PrimaryId": "Steam|12|0", "Goals": 7 }, { "Name": "Me", "PrimaryId": "Epic|AB|0", "Goals": goals }] } })
    }

    #[test]
    fn counts_own_goals_in_rocket_league() {
        let ids = ["Steam|1|".to_owned(), "Epic|ab|".into()];
        let mut g = Goals::default();
        let mut feed = |v: Value| g.feed(&ids, &v);
        assert_eq!((feed(state("a", 1)), feed(state("a", 1)), feed(state("a", 2))), (0, 0, 1));
        // As text, and what isn't about us.
        let text = json!({ "Event": "UpdateState", "Data": state("a", 3)["Data"].to_string() });
        assert_eq!((feed(text), feed(json!({ "Event": "GoalScored", "Data": {} })), feed(json!(4))), (1, 0, 0));
        assert_eq!((feed(state("b", 0)), feed(state("b", 1))), (0, 1));
        // Matches without an id.
        feed(json!({ "Event": "MatchDestroyed", "Data": {} }));
        assert_eq!((feed(state("", 0)), feed(state("", 1)), feed(state("", 0)), feed(state("", 1))), (0, 1, 0, 1));
    }

    #[test]
    fn changes_only_its_own_settings() {
        let old = "[Other]\r\nPacketSendRate=5\r\n\r\n[TAGame.MatchStatsExporter_TA]\r\nPort=49123\r\nPacketSendRate=0\r\n; end\r\n";
        let on = switched(old, true);
        assert_eq!(on, old.replace("PacketSendRate=0", "PacketSendRate=12"));
        assert_eq!((switched(&on, true), switched(&on, false)), (on.clone(), old.to_owned()));
        // Someone else's stays.
        let theirs = old.replace("PacketSendRate=0", "PacketSendRate=30").replace("Port=49123", "Port=5000");
        assert_eq!((switched(&theirs, true), switched(&theirs, false), port_in(&theirs)), (theirs.clone(), theirs.clone(), Some(5000)));
        assert_eq!(switched(old, false), old);
        assert!(is_on(&switched("", true)) && port_in(&switched("[tagame.matchstatsexporter_ta]\nPort=0\n", true)) == Some(PORT));
    }

    #[test]
    fn listens_to_rocket_league() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = port.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut s, _) = port.accept().unwrap();
            let all = [state("a", 0), json!({ "Event": "GoalScored", "Data": {} }), state("a", 1)].map(|v| v.to_string()).concat();
            // In pieces and with a break, but nothing between the messages.
            let (a, b) = all.as_bytes().split_at(200);
            s.write_all(a).unwrap();
            thread::sleep(Duration::from_millis(700));
            s.write_all(b).unwrap();
            thread::sleep(Duration::from_secs(5));
        });
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let ended = stop.clone();
        let t = thread::spawn(move || rocket_league(at, &["Epic|ab|".into()], &ended, move |n| tx.send(n).unwrap()));
        let next = || rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(matches!((next(), next()), (News::Connected, News::Scored(1))));
        stop.store(true, Relaxed);
        t.join().unwrap();
    }

    /// Needs something that answers like the game on port 2999.
    #[test]
    #[ignore]
    fn listens_to_league() {
        let (tx, rx) = mpsc::channel();
        let feed = Feed::start(Source::League, move |n| tx.send(n).unwrap());
        let next = || rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert!(matches!((next(), next(), next()), (News::Connected, News::Scored(1), News::Scored(2))));
        drop(feed);
    }
}
