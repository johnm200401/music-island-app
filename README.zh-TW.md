# Music Island

[English](README.md) | 繁體中文

Windows 桌面上的懸浮「動態島」，用來看和控制 Spotify 正在播放的歌。

## [⬇ 下載 Music Island（Windows 安裝檔）](https://github.com/johnm200401/music-island-app/releases/latest/download/Music-Island-Setup.exe)

點上面的連結就會下載，下載後點兩下安裝。

![操作示範：展開、看歌單、換皮膚、拖曳移動](docs/demo.gif)

![4 款皮膚：經典黑、純黑、淺色、封面色](docs/skins.png)

> Music Island 是獨立的第三方程式，**不是 Spotify 的官方產品**，也沒有得到 Spotify 的認可或贊助。Spotify 是 Spotify AB 的商標。歌曲資訊和封面由 Spotify 提供。

## 功能

- 永遠置頂的膠囊：專輯封面、歌名、可拖曳的進度條、下一首預告
- 點一下展開抽屜：待播清單、歌單與已按讚的歌曲、最近播放、播放裝置、音量
- 每首歌和歌單都能連回 Spotify
- 按讚、隨機、重複播放；滾輪調音量，中鍵靜音，右鍵選單
- 貼齊螢幕邊緣時自動滑出去，只留一條小把手；放在中間時縮成帶進度環的小圓點。點一下就回來
- 換歌時短暫探頭；有全螢幕程式時自動避開
- 圖釘：只釘住細長條，或鎖定展開
- 4 款皮膚：經典黑、純黑、淺色、封面色（底色跟著專輯封面）
- 中文／英文介面，預設跟著 Windows 的語言，可以在設定裡切換
- 記住擺放的位置，安裝後預設開機自動啟動
- 清單上方的設定頁（系統匣選單也有）：皮膚、語言、大小（70～200%）、透明度、收合延遲、平穩呼吸的光暈、重置位置、開機自動啟動。隨時可以在這裡中斷帳號連結

## 需要什麼

- Windows 10 / 11，以及 Spotify 桌面版
- **Spotify Premium**：待播清單、歌單、音量等功能需要。不連結帳號也能看歌名、封面、進度，以及播放和暫停
- 你自己的 **Spotify Client ID**（免費，見下方）

## 安裝與設定

1. [下載安裝檔](https://github.com/johnm200401/music-island-app/releases/latest/download/Music-Island-Setup.exe)並執行。安裝檔沒有數位簽章，Windows 可能會跳出「Windows 已保護您的電腦」，按「其他資訊」→「仍要執行」就能安裝；不放心的話可以照下面的步驟自己編譯。
2. 點一下動態島展開抽屜，看過並同意條款，再照畫面上的三個步驟設定 Client ID：
   1. 按「開啟網頁」，登入 [Spotify 開發者後台](https://developer.spotify.com/dashboard)，按 **Create app**，名稱和說明隨意填。
   2. 按「複製網址」，貼到 **Redirect URIs**，要一字不差：`http://127.0.0.1:43821/callback`。API 勾選 **Web API**，然後儲存。
   3. 在 App 的設定頁複製 **Client ID**，回到動態島按「貼上」。
3. 按「連結 Spotify」，在瀏覽器裡同意授權。

為什麼要自己申請？Spotify 開發模式的 App 只允許少數幾個使用者，所以沒辦法大家共用一組。

### 連結不了？

- 瀏覽器顯示 `INVALID_CLIENT`：Client ID 或 Redirect URI 填錯。回動態島按「取消」，再按「更換 Client ID」。
- 其他狀況可以看紀錄檔 `%APPDATA%\app.musicisland.desktop\island.log`。

## 隱私

完整內容請看[隱私權政策](legal/PRIVACY.zh-TW.md)和[使用者條款](legal/TERMS.zh-TW.md)。簡單來說：

- 只會連線到 Spotify，沒有自己的伺服器，也沒有使用統計。
- 登入憑證用 Windows DPAPI 加密，存在你自己的電腦上；紀錄檔不會寫入憑證。
- 資料都在 `%APPDATA%\app.musicisland.desktop`，瀏覽器快取在 `%LOCALAPPDATA%\app.musicisland.desktop`，刪掉這兩個資料夾就清乾淨了。

## 自己編譯

需要 Node.js、Rust 和 Visual Studio 2022 的 C++ 建置工具。

```powershell
npm install
npm run tauri dev      # 開發模式
npm run tauri build    # 產生安裝檔（src-tauri/target/release/bundle/nsis）
```

查看 Spotify 目前透過 Windows 提供的播放資料：

```powershell
cd src-tauri; cargo run --example smtc_probe
```

## 運作方式

| 資料 | 來源 |
| --- | --- |
| 歌名、封面、播放狀態、進度 | Windows SMTC（`src-tauri/src/smtc.rs`） |
| 待播清單、歌單、音量、點歌 | Spotify Web API，PKCE 登入（`src-tauri/src/spotify.rs`） |

視窗固定大小、從不縮放，展開動畫完全由 CSS 處理；膠囊以外的透明區域用 `SetWindowRgn` 讓滑鼠穿透。更多設計限制寫在 [AGENTS.md](AGENTS.md)。

## 授權

原始碼採用 [MIT](LICENSE)，不包含任何屬於 Spotify 的權利，例如它的標誌。第三方套件的授權見 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)。
