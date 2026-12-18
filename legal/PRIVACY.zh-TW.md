# Music Island 隱私權政策

第 1 版，2026 年 12 月 19 日

Music Island 是免費、開放原始碼的 Windows 程式。它沒有伺服器，作者不會收到你的任何資料。你使用 Music Island，以及它如何蒐集和使用資料，都依照這份政策。

## 會讀取什麼

- 從 Windows：這台電腦的 Spotify 提供的歌名、歌手、專輯、封面、播放狀態和進度。
- 從 Spotify（連結帳號之後才會）：正在播放和接下來的歌、你的歌單和已按讚的歌曲、最近播放、播放裝置、音量、隨機和重複播放，以及你的 Spotify 使用者 ID（用來播放已按讚的歌曲）。

它看不到你的 Spotify 密碼，不會聽聲音，也不會做統計或分析你的喜好。

## 怎麼使用

資料只用來顯示給你看，以及執行你按下的動作。不會販售、不會用於廣告、不會用來訓練 AI，也不會分享給任何人。Music Island 只會連線到 Spotify；和其他 App 一樣，Spotify 會看到你的請求和 IP 位址，請參考 Spotify 自己的隱私權政策。

## 這台電腦上會存什麼

- Spotify 的登入憑證，用 Windows DPAPI 加密，只有你的 Windows 帳號能解開。
- 你的 Spotify Client ID、設定，以及島的位置。
- 內建瀏覽器元件（Microsoft WebView2）暫時保留的封面圖，避免重複下載。
- 錯誤紀錄。裡面沒有憑證、歌名或歌單名稱。

清單和歌曲資料只放在記憶體裡，結束程式就沒有了。

## 中斷連結與刪除

在清單上方的設定頁按「中斷連結」，或在系統匣選單選「中斷 Spotify 帳號連結」。Music Island 會立刻停止向 Spotify 要資料，並刪除登入憑證、清單和暫存的封面圖。你也可以到 https://www.spotify.com/account/apps/ 取消授權。要刪除其他資料，請解除安裝，再刪掉 %APPDATA% 和 %LOCALAPPDATA% 裡名為 app.musicisland.desktop 的資料夾。

## Cookie

Music Island 本身不使用 Cookie，也不讓任何人蒐集你的瀏覽紀錄。登入是在你自己的瀏覽器、Spotify 的網站上進行，Spotify 和它的合作夥伴可能會設定 Cookie。你可以在瀏覽器的設定裡管理或刪除。

## 誰負責

Music Island 怎麼處理你的資料，由 Music Island 依這份政策負責，不是 Spotify。你使用的是自己的 Spotify Client ID，所以你以開發者身分接受的 Spotify 條款也適用於你。

## 聯絡方式

對你的資料有疑問，請到 https://github.com/johnm200401/music-island-app/issues 提出。那裡是公開的，請不要寫私人資料。這份政策如果有重要的修改，程式會再次請你同意。
