# Music Island privacy policy

Version 1, 19 December 2026

Music Island is a free, open-source Windows program. It has no server. Its authors do not receive any of your information. Your use of Music Island, and how it collects and uses data, is subject to this policy.

## What it reads

- From Windows: the song, artist, album, cover art, play state and position that the Spotify app on this computer reports.
- From Spotify, only after you link your account: what is playing and next in the queue, your playlists and Liked Songs, recently played songs, your devices, volume, shuffle and repeat, and your Spotify user ID (to play your Liked Songs).

It never sees your Spotify password, does not listen to sound, and does not build statistics or profiles.

## How it is used

The information is used only to show it to you and to carry out what you click. It is not sold, not used for advertising, not used to train AI, and not shared with anyone. The only service Music Island talks to is Spotify, which sees your requests and your IP address as it does with any app; see Spotify's own privacy policy.

## What is stored on this computer

- A sign-in token from Spotify, encrypted with Windows DPAPI for your Windows account.
- Your Spotify Client ID, your settings and the position of the island.
- Cover art that the built-in browser component (Microsoft WebView2) keeps for a short time to avoid loading it again.
- A log of errors. It contains no tokens, song names or playlist names.

Lists and song details are kept only in memory and are gone when you quit.

## Unlinking and deleting

Choose "Unlink" on the settings page of the drawer, or "Unlink Spotify account" in the tray menu. Music Island immediately stops asking Spotify for data and deletes the sign-in token, the lists and the cached cover art. You can also withdraw access at https://www.spotify.com/account/apps/. To remove everything else, uninstall the program and delete the folders named app.musicisland.desktop in %APPDATA% and %LOCALAPPDATA%.

## Cookies

Music Island itself sets no cookies and allows nobody to collect browsing information. Signing in happens in your own browser on Spotify's website, where Spotify and its partners may set cookies. You can manage or delete those in the settings of your browser.

## Who is responsible

Music Island, not Spotify, is responsible for what Music Island does with your data under this policy. You use your own Spotify Client ID, so the terms you accepted with Spotify as a developer apply to you as well.

## Contact

Questions about your information: open an issue at https://github.com/johnm200401/music-island-app/issues. Issues are public, so please do not include private details. A change to this policy that matters will be shown in the program for you to agree to again.
