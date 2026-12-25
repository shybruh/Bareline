<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img src="docs/logo-light.svg" alt="" width="88">
  </picture>
</p>

<h1 align="center">Bareline</h1>

<p align="center">
  Audio mixer and game clipper for Windows, in one small app.<br>
  <a href="https://github.com/shybruh/bareline/releases/latest/download/Bareline-setup.exe"><b>Installer</b></a>
  ·
  <a href="https://github.com/shybruh/bareline/releases/latest/download/Bareline-portable.exe"><b>Portable</b></a>
  ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/audio.png" alt="The mixer with an EQ" width="820">
</p>

## Audio

- Channels for game, chat, media and mic. Apps are sorted into them by themselves.
- EQ, compressor, gate, noise suppression, de-esser, limiter, reverb, pitch and more, plus your own VST plugins.
- Turn on **All apps** on the mic channel and everything that uses that mic hears your effects: Discord, games, OBS, your browser. There is no virtual mic to pick.
- Streaming an app on Discord works while its channel has no effects and plays on Main. Channels where it doesn't are marked.

## Clips

- Save the last 15 seconds to 5 minutes with a hotkey, or record the whole game.
- Game, chat, media and mic stay on separate tracks, so you can still mix them later.
- Pick the resolution, frame rate, encoder and quality, or set a bitrate up to 200 Mbps.
- Kills are marked on the timeline, and a few in a row can save a clip.
- Cut the dead space between kills with one button.
- Export to 20, 50 or 100 MB, or pick a size from 5 to 1000 MB, and drag the file into Discord.

Currently supported, with more games coming soon:

| Game | How it finds kills |
| --- | --- |
| Counter-Strike 2 | Game State Integration |
| League of Legends | Live Client Data API |
| Rocket League (goals) | Stats API |
| Overwatch, Valorant | Looks at the recorded picture |

Nothing is injected into a game and no game memory is read.

## Compared to GG

Both recording Counter-Strike 2 at 1080p, 60 fps, H.264:

| | Bareline | GG |
| --- | ---: | ---: |
| Average FPS lost | **1.1%** | 3.0% |
| 1% low FPS lost | **1.6%** | 16.0% |
| CPU | **0.5%** | 1.5% |
| Memory while recording | **378 MB** | 901 MB |
| Memory in the tray | **12 MB** | 283 MB |
| Size on disk | **11 MB** | 1,320 MB |

<sub>December 2026 on one PC (Ryzen 7 5700X3D, RTX 3060). FPS is from one 60-second run each, standing still on Mirage, against 537 FPS with neither app open. Memory while recording depends on the clip length.</sub>

## Hotkeys

| Keys | |
| --- | --- |
| `Alt+F10` | Save clip |
| `Alt+F9` | Start or stop recording |
| `Alt+M` | Mute mic |

They can be changed in Settings.

## Good to know

- Needs 64-bit Windows 10 or 11, and a graphics card that can encode video for clips.
- The app isn't code-signed, so SmartScreen may warn the first time (*More info → Run anyway*).
- Updates are downloaded from GitHub in the background and installed when you press Restart. This works for the portable app too.
- The portable app is a single file. Its settings are in `%APPDATA%\dev.bareline.desktop`.
- **All apps** works on the mic picked in Bareline. Programs that bypass Windows' own audio, such as music software using ASIO, still get the plain mic. Built-in effects keep working when Bareline is closed, VST plugins need it open.
- **All apps** asks for admin rights once. It adds an audio effect to your mic and lets Windows load audio effects that Microsoft hasn't signed. Turning it off, or uninstalling Bareline, puts both back. With the portable app, turn it off before you delete the file.

## Building

Needs [Node.js](https://nodejs.org) 22, [pnpm](https://pnpm.io) 10, [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
pnpm install
pnpm tauri dev
pnpm tauri build
```

<details>
<summary>Making a release</summary>

1. Change `version` in `package.json` and add that version to `CHANGELOG.md`. The app shows the same text under *What's new*.
2. Push a tag with the same version:

   ```
   git tag v0.1.0
   git push origin v0.1.0
   ```

GitHub Actions then builds the installer and the portable app and publishes both. The repository needs the secret `TAURI_SIGNING_PRIVATE_KEY`, whose public half is in `src-tauri/tauri.conf.json`. Updates that weren't signed with it are refused.

</details>

---

**License:** [MIT](LICENSE)

**AI use:** Bareline is developed with the help of AI coding assistants (Claude and Qwen 4), used for writing code and documentation. Every change is tested before release.
