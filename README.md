# Tune TUI

A terminal YouTube music browser written in Rust. It searches public YouTube uploads with `yt-dlp` and plays the selected result with MPV. MPV uses yt-dlp's extractor and selects the best available video and audio streams (`bestvideo*+bestaudio/best`); it opens a video window when the selected upload has video.

## Requirements

- Rust toolchain (edition 2021)
- `yt-dlp`
- `mpv` built with yt-dlp support
- `curl` (downloads the selected video's thumbnail)
- `chafa` (optional; improves thumbnails and uses supported terminal image protocols when available)
- `kitten` from Kitty (optional, for sharp native terminal image display)

On Arch Linux: `sudo pacman -S rust yt-dlp mpv`

On Windows, install Rust with rustup and make sure `yt-dlp.exe` and `mpv.exe` are on `PATH`. `curl.exe` enables thumbnail downloads and is optional.

## Install

On Linux or macOS, install from the `main` branch with:

```sh
curl -fsSL https://raw.githubusercontent.com/hxrshu0/tune-tui/main/install.sh | sh
```

On Windows, run this in PowerShell:

```powershell
irm https://raw.githubusercontent.com/hxrshu0/tune-tui/main/install.ps1 | iex
```

The Windows installer builds the app and installs it with Cargo. If `tune-tui` is not found afterward, add `%USERPROFILE%\.cargo\bin` to `PATH`.

## Updating

Tune TUI checks GitHub for a newer `main` commit at startup and every 30 minutes when it has an internet connection. When an update is found, the header shows an update prompt. Press `u` to close Tune TUI and install the update. If the search field has text, press `Esc` first, then `u`.

You can also update manually. On Linux or macOS, run:

```sh
curl -fsSL https://raw.githubusercontent.com/hxrshu0/tune-tui/main/update.sh | sh
```

On Windows, run this in PowerShell:

```powershell
irm https://raw.githubusercontent.com/hxrshu0/tune-tui/main/update.ps1 | iex
```

## Run

```sh
cargo run --release
```

Type a query in the search box and press Enter. Results come from YouTube uploads, up to 50 per search. Select a result and press Enter to play it. Search history is saved at `$XDG_DATA_HOME/tune-tui/history.json` or `~/.local/share/tune-tui/history.json` on Linux/macOS, and `%LOCALAPPDATA%\tune-tui\history.json` on Windows.

The selected result's thumbnail and channel details appear in the right sidebar. Kitty terminals use `kitten icat`; when Chafa is installed, other terminals use Chafa to select a supported image format, including Kitty, iTerm2, Sixel, or colored text art. Without Chafa, Tune TUI uses its built-in Braille fallback. A terminal must support a pixel-image protocol to show the original image sharply; terminals without one use text art. If the download fails, the sidebar shows a fallback message.

Install Chafa with your system package manager. On Arch Linux, run `sudo pacman -S chafa`; on Windows, run `winget install hpjansson.Chafa`. See the [Chafa download page](https://hpjansson.org/chafa/download/) for other systems.

## Keys

| Key | Action |
| --- | --- |
| `/` | Focus search |
| `Enter` | Search while typing; play selected result otherwise |
| `h`/`l`, `Tab`, `1`, `2` | Switch between results and history |
| `j`/`k`, `↑`/`↓` | Select a track |
| `g`/`G` | Jump to first/last track |
| `Space` | Play/pause |
| `s` | Stop playback |
| `o` | Open the current track in an external player |
| `t`/`T` | Cycle themes forward/backward |
| `←`/`→` | Seek 5 seconds |
| `[`/`]` | Seek 15 seconds |
| `+`/`-` | Change volume |
| `r` | Toggle track loop |
| `u` | Install an available update |
| `n`/`p` | Next/previous in the current list |
| `q` | Quit |

Mouse support: click the search box or tabs, click a track to select it, double-click to play, click the seek bar to jump, and use the scroll wheel over the list or player to move through tracks or adjust volume.

## Themes

Press `t` to cycle through Rose Pine, Catppuccin Mocha, Tokyo Night, and Green. Press `T` to cycle backwards. The selected theme is saved in `theme.json` alongside the playback history and restored at launch.

## External players

Press `o` to hand the current track to an external player. By default this starts `vlc`; set `TUNE_TUI_EXTERNAL_PLAYER` to another executable name or path to choose a different player. The app asks yt-dlp for the best single audio/video stream URL and passes it as one argument, so the player needs to support direct HTTP media streams. VLC and MPV generally do; other players depend on their installed codecs and stream support. External players run independently, so their controls are not linked to the TUI. The built-in MPV player remains the option for full TUI controls and best separate video/audio stream selection.

On Windows, set `TUNE_TUI_EXTERNAL_PLAYER` to an installed player executable such as `vlc.exe` or `mpv.exe` if you want to use the `o` key with an external player.
