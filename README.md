# Music Island

English | [繁體中文](README.zh-TW.md)

A floating "dynamic island" for the Windows desktop that shows and controls what Spotify is playing.

## [⬇ Download Music Island (Windows installer)](https://github.com/johnm200401/music-island-app/releases/latest/download/Music-Island-Setup.exe)

Click the link above, then run the downloaded file.

![Demo: opening the drawer, playlists, changing skins, dragging](docs/demo-en.gif)

![Four skins: Classic dark, Pure black, Light, Album color](docs/skins-en.png)

> Music Island is an independent third-party app. It is **not an official Spotify product** and is not endorsed or sponsored by Spotify. Spotify is a trademark of Spotify AB. Song information and cover art are supplied and made available by Spotify.

## Features

- An always-on-top capsule with the album art, song title, a draggable progress bar and the next song
- Click it to open a drawer: queue, playlists and Liked Songs, recently played, devices, volume
- Every song and playlist links back to Spotify
- Like, shuffle, repeat; mouse wheel for volume, middle click to mute, right-click menu
- Slides off when docked to a screen edge, leaving a small handle; shrinks to a small dot with a progress ring anywhere else. One click brings it back
- Peeks out when the song changes, and stays out of the way of fullscreen apps
- Pin only the bar, or keep the whole drawer open
- Four skins: Classic dark, Pure black, Light, and Album color (the background follows the album art)
- English and Traditional Chinese, following the Windows language by default
- Remembers where you put it, and starts with Windows by default
- Settings page in the drawer (also in the tray menu): skin, language, size (70–200%), opacity, collapse delay, a calm glow, reset position, start with Windows. You can unlink your account there at any time

## Requirements

- Windows 10 / 11 and the Spotify desktop app
- **Spotify Premium** for the queue, playlists, volume and so on. Without linking an account you still get the title, album art, progress and play / pause
- Your own **Spotify Client ID** (free, see below)

## Install and set up

1. [Download the installer](https://github.com/johnm200401/music-island-app/releases/latest/download/Music-Island-Setup.exe) and run it. It is not code-signed, so Windows may show "Windows protected your PC"; click **More info**, then **Run anyway**. If you would rather not trust it, build it yourself as described below.
2. Click the island to open the drawer, read and accept the terms, and follow the three steps on screen:
   1. Click **Open**, sign in to the [Spotify developer dashboard](https://developer.spotify.com/dashboard) and click **Create app**. Any name and description will do.
   2. Click **Copy URL** and paste it into **Redirect URIs**. It must match exactly: `http://127.0.0.1:43821/callback`. Tick **Web API** and save.
   3. Copy the **Client ID** from the app's settings, go back to the island and click **Paste**.
3. Click **Link Spotify** and agree in your browser.

Why your own? Spotify apps in development mode only admit a handful of users, so one ID cannot be shared by everyone.

### Cannot link?

- The browser says `INVALID_CLIENT`: the Client ID or the Redirect URI is wrong. Click **Cancel** on the island, then **Change Client ID**.
- For anything else, look at the log: `%APPDATA%\app.musicisland.desktop\island.log`.

## Privacy

The full text: [privacy policy](legal/PRIVACY.md) and [end-user agreement](legal/TERMS.md). In short:

- It only talks to Spotify. There is no server of ours and no usage tracking.
- Your sign-in is stored on your own computer, encrypted with Windows DPAPI, and never written to the log.
- Everything lives in `%APPDATA%\app.musicisland.desktop` (and the browser cache, with cover art for a short time, in `%LOCALAPPDATA%\app.musicisland.desktop`); delete those folders to remove it all.

## Build it yourself

You need Node.js, Rust and the C++ build tools of Visual Studio 2022.

```powershell
npm install
npm run tauri dev      # development
npm run tauri build    # installer, in src-tauri/target/release/bundle/nsis
```

To see what Spotify reports through Windows:

```powershell
cd src-tauri; cargo run --example smtc_probe
```

## How it works

| Data | Source |
| --- | --- |
| Title, album art, play state, progress | Windows SMTC (`src-tauri/src/smtc.rs`) |
| Queue, playlists, volume, playing a song | Spotify Web API with PKCE sign-in (`src-tauri/src/spotify.rs`) |

The window has a fixed size and never resizes; the animations are pure CSS. Clicks pass through everything outside the capsule thanks to `SetWindowRgn`. More design constraints are in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE) for the source code. This gives no rights to anything that belongs to Spotify, including its logo. Licenses of third-party packages: [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
