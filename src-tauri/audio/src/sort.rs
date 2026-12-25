//! Guesses which channel an app belongs on. No guess is better than a wrong
//! one, so anything unclear stays where it is.

use crate::hub::App;
use crate::settings::{Assigned, ChannelId, State};
use crate::win::registry::{Key, HKEY_CURRENT_USER};
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

const CHAT: &[&str] = &[
    "discord", "discordptb", "discordcanary", "discorddevelopment", "vesktop", "legcord", "teamspeak", "ts3client_win64", "ts3client_win32",
    "mumble", "ventrilo", "guilded", "element", "slack", "ms-teams", "teams", "msteams", "skype", "zoom", "webex", "telegram", "ayugram",
    "whatsapp", "whatsapp.root", "signal", "viber", "line", "wechat", "weixin", "qq", "facetime",
];

const MEDIA: &[&str] = &[
    // Browsers
    "chrome", "firefox", "msedge", "msedgewebview2", "brave", "opera", "vivaldi", "zen", "librewolf", "waterfox", "floorp", "thorium",
    "chromium", "arc", "palemoon", "browser",
    // Players
    "spotify", "vlc", "mpv", "mpvnet", "mpc-hc", "mpc-hc64", "mpc-be", "mpc-be64", "foobar2000", "musicbee", "winamp", "aimp", "itunes",
    "applemusic", "tidal", "tidalplayer", "deezer", "qobuz", "potplayer", "potplayer64", "potplayermini", "potplayermini64", "wmplayer",
    "microsoft.media.player", "video.ui", "plex", "plexamp", "stremio", "jellyfinmediaplayer", "kodi", "cider", "strawberry", "clementine",
    "youtube music", "youtube-music", "ytmdesktop", "youtube music desktop app", "netflix", "smplayer", "dopamine", "nuclear",
];

/// Often found among games without being one.
const NEITHER: &[&str] = &[
    // Launchers and what comes with them
    "steam", "steamwebhelper", "steamservice", "gameoverlayui", "epicgameslauncher", "epicwebhelper", "riotclientservices", "riotclientux",
    "riot client", "battle.net", "agent", "eadesktop", "ealauncher", "origin", "ubisoftconnect", "upc", "uplaywebcore", "galaxyclient",
    "playnite.desktopapp", "playnite.fullscreenapp", "rockstar-games-launcher", "launcher", "socialclubhelper", "leagueclient",
    "leagueclientux", "unitycrashhandler64", "crashreportclient", "easyanticheat", "beservice",
    // Tools sold on Steam
    "wallpaper32", "wallpaper64", "wallpaperservice32", "webwallpaper32", "soundpad", "voicemod", "obs64", "obs32", "blender", "aseprite",
    "vrserver", "vrmonitor", "vrdashboard", "vrcompositor", "ds4windows", "rainmeter", "fl64", "reaper", "ableton live",
];

/// Games that are easy to miss from where they are installed.
const GAMES: &[&str] = &[
    "robloxplayerbeta", "minecraft.windows", "javaw", "osu!", "fivem", "fivem_gtaprocess", "genshinimpact", "starrail", "zenlesszonezero",
    "league of legends", "valorant-win64-shipping", "cs2", "dolphin", "pcsx2-qt", "rpcs3", "retroarch", "ryujinx",
    "rainbowsix", "rainbowsix_be", "rainbowsix_vulkan", "rainbowsix_dx11",
];

/// Folders that stores put their games in.
const STORES: &[&str] = &[
    r"\steamapps\common\",
    r"\xboxgames\",
    r"\riot games\",
    r"\epic games\",
    r"\gog games\",
    r"\gog galaxy\games\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\origin games\",
    r"\rockstar games\",
    r"\hoyoplay\games\",
    r"\games\",
];

/// Files that game engines leave next to a game, or up to three folders above.
const ENGINES: &[&str] = &["UnityPlayer.dll", "steam_api64.dll", "steam_api.dll", "GameAssembly.dll", "EOSSDK-Win64-Shipping.dll"];

#[derive(Default)]
pub struct Guesser {
    /// What Windows' own Game Mode has recognised as games so far.
    known: HashSet<String>,
    read: Option<Instant>,
}

/// How long to go without looking for new ones.
const FRESH: Duration = Duration::from_secs(4);

impl Guesser {
    pub fn channel(&mut self, path: &str) -> Option<ChannelId> {
        if let Some(by_name) = by_name(path) {
            return by_name;
        }
        let game = by_folder(path) || self.known(path) || has_engine(path);
        game.then_some(ChannelId::Game)
    }

    fn known(&mut self, path: &str) -> bool {
        let path = path.to_lowercase();
        // A new game may have been added since.
        if !is_among(&self.known, &path) && self.read.is_none_or(|t| t.elapsed() > FRESH) {
            self.known = games_windows_knows();
            self.read = Some(Instant::now());
        }
        is_among(&self.known, &path)
    }
}

/// Some anti-cheats hide the folder, so then the file name has to do.
fn is_among(known: &HashSet<String>, path: &str) -> bool {
    if path.contains('\\') {
        return known.contains(path);
    }
    !path.is_empty() && known.iter().any(|k| k.rsplit('\\').next() == Some(path))
}

impl State {
    /// Puts apps we haven't seen before on their channel. True if there were
    /// any. The UI does the same, so both end up with the same list.
    pub fn sort(&mut self, apps: &[App]) -> bool {
        let before = self.sorted.len();
        for a in apps {
            let Some(channel) = a.guess.filter(|_| !self.sorted.contains(&a.id)) else { continue };
            self.sorted.push(a.id.clone());
            if !self.apps.iter().any(|x| x.id == a.id) {
                self.apps.push(Assigned { id: a.id.clone(), name: a.name.clone(), channel });
            }
        }
        self.sorted.len() > before
    }
}

fn games_windows_knows() -> HashSet<String> {
    let Ok(all) = Key::read(HKEY_CURRENT_USER, r"System\GameConfigStore\Children") else { return HashSet::new() };
    all.children()
        .iter()
        .filter_map(|id| Key::read(all.handle(), id).ok()?.text("MatchedExeFullPath"))
        .map(|p| p.to_lowercase())
        .collect()
}

/// `Some(None)` means it is known not to belong anywhere.
fn by_name(path: &str) -> Option<Option<ChannelId>> {
    let path = path.to_lowercase();
    let file = path.rsplit('\\').next().unwrap_or_default();
    let stem = file.strip_suffix(".exe").unwrap_or(file);
    if stem.is_empty() || NEITHER.contains(&stem) || path.contains(r"\windows\") {
        Some(None)
    } else if CHAT.contains(&stem) {
        Some(Some(ChannelId::Chat))
    } else if MEDIA.contains(&stem) {
        Some(Some(ChannelId::Media))
    } else if GAMES.contains(&stem) || stem.ends_with("-win64-shipping") {
        Some(Some(ChannelId::Game))
    } else {
        None
    }
}

fn by_folder(path: &str) -> bool {
    let path = path.to_lowercase();
    STORES.iter().any(|s| path.contains(s))
}

fn has_engine(path: &str) -> bool {
    Path::new(path).ancestors().skip(1).take(4).filter(|d| d.parent().is_some()).any(|d| ENGINES.iter().any(|f| d.join(f).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_the_usual_suspects() {
        let mut g = Guesser { known: HashSet::new(), read: Some(Instant::now()) };
        let mut at = |p: &str| g.channel(p);
        assert_eq!(at(r"C:\Users\a\AppData\Local\Discord\app-1.0.9\Discord.exe"), Some(ChannelId::Chat));
        assert_eq!(at(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"), Some(ChannelId::Media));
        assert_eq!(at(r"C:\Program Files\WindowsApps\SpotifyAB\Spotify.exe"), Some(ChannelId::Media));
        assert_eq!(at(r"F:\SteamLibrary\steamapps\common\Portal 2\portal2.exe"), Some(ChannelId::Game));
        assert_eq!(at(r"H:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe"), Some(ChannelId::Game));
        assert_eq!(at("VALORANT-Win64-Shipping.exe"), Some(ChannelId::Game));
        assert_eq!(at(r"C:\Riot Games\Riot Client\RiotClientServices.exe"), None);
        assert_eq!(at(r"C:\Program Files (x86)\Steam\steam.exe"), None);
        assert_eq!(at(r"D:\SteamLibrary\steamapps\common\wallpaper_engine\wallpaper64.exe"), None);
        assert_eq!(at(r"C:\Windows\System32\svchost.exe"), None);
        assert_eq!(at(r"C:\Tools\something.exe"), None);
        assert_eq!(at("RainbowSix.exe"), Some(ChannelId::Game));
        assert_eq!(at(r"E:\Siege\RainbowSix_Vulkan.exe"), Some(ChannelId::Game));
        assert_eq!(at(""), None);
    }

    #[test]
    fn knows_a_game_that_hides_its_folder() {
        let known = HashSet::from([r"d:\stuff\some game\game.exe".to_owned()]);
        assert!(is_among(&known, r"d:\stuff\some game\game.exe"));
        assert!(is_among(&known, "game.exe"));
        assert!(!is_among(&known, r"c:\elsewhere\game.exe"));
        assert!(!is_among(&known, "me.exe"));
        assert!(!is_among(&known, ""));
    }

    #[test]
    fn finds_out_later_that_something_is_a_game() {
        let mut g = Guesser { known: HashSet::new(), read: Some(Instant::now()) };
        let path = r"C:\Tools\something.exe";
        assert_eq!(g.channel(path), None);
        g.known.insert(path.to_lowercase());
        assert_eq!(g.channel(path), Some(ChannelId::Game));
    }

    #[test]
    fn sorts_an_app_only_once() {
        let app = |id: &str, guess| App { id: id.into(), name: id.into(), live: true, guess };
        let main = crate::settings::Main { volume: 100.0, muted: false, output: "default".into() };
        let mut s = State { channels: vec![], main, solo: None, listening: false, apps: vec![], sorted: vec![] };
        let all = [app("cs2.exe", Some(ChannelId::Game)), app("tool.exe", None)];
        assert!(s.sort(&all));
        assert_eq!((s.apps.len(), s.apps[0].channel), (1, ChannelId::Game));
        assert!(!s.sort(&all));
        // Taken off by the user, so it stays off.
        s.apps.clear();
        assert!(!s.sort(&all) && s.apps.is_empty());
    }

    #[test]
    fn a_window_that_slept_does_not_undo_it() {
        let main = crate::settings::Main { volume: 100.0, muted: false, output: "default".into() };
        let asleep = State { channels: vec![], main, solo: None, listening: false, apps: vec![], sorted: vec![] };
        let all = [App { id: "cs2.exe".into(), name: "cs2".into(), live: true, guess: Some(ChannelId::Game) }];
        // The game starts and gets sorted without the window.
        let mut ours = asleep.clone();
        assert!(ours.sort(&all));
        // The window sends what it still had.
        let mut late = asleep;
        late.sort(&all);
        assert_eq!((late.apps.len(), &late.sorted), (1, &ours.sorted));
    }
}
