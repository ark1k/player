# Music Player — Windows 版

輕量本地音樂播放器，Windows 桌面版。介面沿用網頁版 **v18**（書面語），
後端改為原生 Rust（Tauri v2 + WebView2），解決網頁版做不到的三件事：
**記住音樂庫**、**Discord 自動偵測**、**背景省電**。

> ⚠️ 本專案在 Linux 虛擬機上完成，**沒有在這裡產出 .exe**。
> Windows .exe 必須在 Windows 電腦上 build（見 [BUILD_WINDOWS.md](BUILD_WINDOWS.md)）。
> 專案本身是完整、可 build 的；下面列明已驗證與未驗證的部分。

## 為何選 Tauri 而不是 Electron

|  | Tauri v2（本專案） | Electron |
|---|---|---|
| 執行時 | 用 Windows 內建 WebView2，不另帶 Chromium | 每個 App 自帶一份 Chromium（~150–200 MB） |
| 記憶體（閒置） | 約 30–80 MB | 約 200–400 MB |
| 後端語言 | Rust，編譯成原生碼，省電模式下幾乎零佔用 | Node.js 常駐，背景仍跑事件循環 |
| 安裝包 | 約 5–10 MB（WebView2 由系統提供） | 約 80–150 MB |
| 背景資源 | Rust 後端可完全停下計時器、掛起音訊 | 渲染進程與主進程難以真正停下 |

使用者要求「後台運作唔好食咁多電腦資源」——這正是選 Tauri 的原因。
Electron 即使閒置也要養住一個 Chromium，Tauri 只養一個 WebView2 加一個
幾 MB 的 Rust 後端。

## 功能（沿用 v18，全部保留）

- 全部瀏覽器可播放格式：FLAC / MP3 / WAV / OGG / M4A / AAC / Opus / AIFF
- 串流式介面：左側音樂庫 / 播放清單、底部播放器（磨砂半透明、頂部細進度線、
  滑鼠懸停顯示 0:00 時間、目前 / 總時間）、全屏播放器（封面 / 歌詞 / 接下來，
  歌詞與接下來均為左右並排：左封面、右歌詞或隊列）
- 單擊選取 / 雙擊播放（400ms 內）、整行拖動排序（FLIP 動畫）、
  讚好心心（對稱置中 SVG，空心 / 實心紅）、新增至播放清單面板、
  播放清單拼貼封面（1 張全幅、2 張並排、3–4 張 2×2）與自訂圖片、改名
- 歌詞：LRCLIB 優先（原語言評分：假名=日文、諺文=韓文、漢字=中文、拉丁=英文），
  兩步搜尋（歌名 + 歌手搵唔到，先至淨係歌名搵，但要過時長把關，見 v1.0.6）、
  lyrics.ovh 後備、.lrc / .txt 自動配對；32px 大字（20–48px 可調）、隱藏捲軸、
  未唱歌詞較暗、新亮起歌詞柔和白色光暈（顏色 / 強度可調）
- 設定：播放、聲音、10 段均衡器、歌詞、主題、外觀、介面版本、迷你播放器、
  應用程式圖標（12 個原創 SVG 預設，無標題）、Discord、說明，**新增「效能」頁**
- 封面主色提取（48×48 飽和度加權）為每首歌著色進度條、播放鍵與當前歌詞
- 歌單歌手名在歌名下方一行顯示；程式內不設文字選取（搜尋框 / 輸入框除外），
  歌曲行不再有「點按一下選擇，點按兩下播放」的懸停說明

## Windows 版新增的原生功能

### 1. 參考式音樂庫（foobar2000 模式）——記住歌庫，不複製歌
- `src-tauri/src/library.rs`：遞迴掃描使用者指定的資料夾，讀取標籤
  （歌名 / 歌手 / 專輯 / 時長 / 取樣率 kHz / 位元深度 bit / 位元率 kbps），
  **只存路徑 + 標籤索引，絕不複製、移動音訊檔案**。
- `src-tauri/src/store.rs`：SQLite 索引存於 `%APPDATA%\Music Player\library.db`，
  幾千首歌只有數 MB；播放清單 / 設定只有數 KB。重開後音樂庫、播放清單、
  讚好歌曲、設定全部保留（網頁版重整即失）。
- 檔案監看：只監看已加入的資料夾，變更時 debounce（2 秒）後通知前端重掃，
  不會短時間內重複掃描。
- **持久化已修復**：舊版單首加入的歌只讀標籤不寫庫、播放清單 / 讚好 / 設定
  只存在記憶體，所以關閉程式後歌會消失。現在單首加入即時寫入 SQLite
 （`upsert_track_cmd`），播放清單 / 設定在每次改動後 200ms 內寫庫
  （`save_playlists_cmd` / `save_setting_cmd`），刪除 / 清空亦同步刪庫；
  資料夾缺失或改名時舊記錄會保留，不會被自動刪除。重開後亦會還原上次
  播放的歌曲（不自動播放）。
- **拖放已修復（再修一次）**：舊版拖放走瀏覽器 DataTransfer + `getAsFileSystemHandle()`，
  WebView2 會彈「將檔案上傳到此網站？」確認，資料夾拖放亦經常讀不到。
  上一批改由 Tauri 拖放事件（`tauri://drag-drop`，另有 Rust 轉發的
  `mp-drop-paths` 後備）以絕對路徑呼叫 `add_dropped_paths_cmd`，但用家
  實測仍然拉唔到檔入去——根因是前端監聽器只在主 script 尾段註冊一次，
  若嗰陣 `window.__TAURI__` 未注入就會靜靜哋註冊唔到，之後拖放咩反應
  都冇（`tauri-bridge.js` 自己都有等注入的 retry，證明注入時序唔係保證）。
  今次再修：(1) 前端改做重試式註冊（每 500ms 試一次，最多 10 秒，
  `mp-native-ready` 時再試）；(2) Rust 的 `on_window_event` 收到系統
  拖放後直接在 Rust 做掃描 + 寫庫，再發 `mp-drop-done` 連同結果返前端
  合併——呢條路完全唔依賴前端監聽器；(3) 三路以路徑簽名去重（500ms 內
  同一批只處理一次，以前 2 秒去重會令快速重試同一批拖放被靜靜忽略）；
  (4) 檔案監看的 `library-changed` 以前前端根本冇監聽，現已接上，
  會由資料庫重讀 + 重掃已知資料夾合併。資料夾遞迴掃描、單個音訊檔讀
  標籤、混合拖入（檔案 + 資料夾一齊）、.lrc/.txt 配對歌詞、單獨拖放圖片
  釘選封面，全部即時寫入 SQLite 並經 asset 協定播放，拖放後有 toast
  講明加咗幾多首。

### 1a. 無邊框視窗：右上角 ✕ 直接結束程式
- 主視窗與迷你播放器視窗均為無邊框（`decorations: false`），頂部是自訂
  標題列：左側標題可拖動視窗，右上角為最小化 / 最大化 / 關閉。
  主視窗按 ✕ 會直接結束整個程式（舊版是縮到系統匣）；系統匣選單的
  「結束」仍可用。迷你播放器視窗的 ✕ 只關迷你視窗，不結束程式。
  視窗仍可調整大小，最小 720×480，介面自適應（見下）。

### 1b. 迷你播放器：與主視窗同步的獨立視窗
- 舊版迷你播放器是主視窗內的一張卡片，而 Tauri 的迷你視窗載入同一份
  `index.html` 卻跑另一份獨立狀態，所以迷你視窗永遠是 0 首歌。
  現在以視窗 label 分辨：迷你視窗不自己播歌、不載入自己的歌庫，只顯示
  主視窗經 Tauri 事件發來的 `mp-state`（歌名 / 歌手 / 封面 / 進度 /
  播放狀態 / 讚好 / 總數）；迷你視窗的按鈕經 `mp-command` 發回主視窗
  執行（播放 / 暫停 / 上一首 / 下一首 / 展開）。迷你視窗開啟或取得
  焦點時會發 `mp-request-state` 問主視窗再發一次完整狀態。
- 迷你視窗同樣無邊框，可拖動（標題區），滑鼠移到上面會顯示固定在最上層
  （釘選）、展開完整播放頁、關閉迷你播放器三個按鈕。

### 1c. 媒體鍵（Windows 系統級）
- Rust 以 `tauri-plugin-global-shortcut` 系統級註冊播放 / 暫停、上一首、
  下一首、停止媒體鍵，鍵盤 / 耳機媒體鍵在程式背景、最小化時一樣收到。
  舊版轉發用合成 KeyboardEvent（只填 `key` 不填 `code`），主程式以
  `e.code === "Space"` 判斷，所以媒體鍵從來沒有生效；現改為直接呼叫
  `window.__mpMediaKey`。程式內快捷鍵（空白鍵等）不變；Windows 的
  系統媒體控制（SMTC）則由 WebView2 的 `navigator.mediaSession` 提供。

### 1d. 歌詞右緣不再食字
- 歌詞欄收窄封面欄、加大右側留白，長歌詞行准許斷字換行，不再被視窗
  右邊緣切走最後一個字。

### 1e. 細視窗不再穿版（720px 最小視窗）
- 根因有二：(1) 底部播放器右邊區是 `flex:1 1 0 + justify-content:flex-end`，
  內容闊過盒子時會向左溢出，壓住中間控制鍵 / 時間 / 音量；(2) 900px
  以下側欄改做頂部排列，令頁面變高出垂直 scrollbar，760px 以下底部
  播放器改做三行換行又令高度估算失準，右邊按鈕被切走。
- 現在底部播放器永遠單行：歌名區縮（標題截斷）、控制區與右邊區固定
  闊度不縮，音量 slider 在 1100px 以下收起（喇叭靜音掣保留），歌詞 /
  隊列 / 迷你播放器掣在 900px 以下收起（全屏頁仍用到，輸出裝置掣保留），
  控制鍵在 900 / 760px 逐級縮細；側欄 900px 收窄至 190px，760px 摺成
  60px 圖示欄，主內容區不再被切走。由 1280px 拉細到 720×480 都唔會
  有元素穿出邊緣、互相重疊或出現不必要的 scrollbar。

### 1f. 輸出裝置圖示、主播放掣、循環「1」徽章
- 輸出裝置切換掣改用使用者提供的圖示（左邊喇叭 + 右邊裝置），音量掣
  繼續用喇叭圖示，兩個掣唔再共用同一個圖示。
- 主播放掣（紫色圓形）舊版用兩行獨立 inline style 輪流開關 ▶ 同 ❚❚
  兩個圖示，唔同步時會一齊顯示，好似有兩個 Play 掣並排；現改為一個
  `.playing` class 由 CSS 保證兩個圖示互斥，永遠只顯示其中一個（迷你
  播放器同理）。循環掣的「1」徽章預設由 CSS 收起，只有單曲循環模式
  先顯示，關閉 / 全部循環唔會有數字徽章。
- **靜音掣（拉細視窗 bug，再修）**：靜音掣用同一套脆弱做法——兩個
  svg（喇叭 / 靜音）用 inline `style.display` 輪流開關，拉細視窗、
  音量 slider 收起後只剩呢個掣，兩個圖示一齊顯示、擠在一起。現改為
  `.muted` class + 兩個圖示絕對疊放（就算同時顯示都會完全重疊，永遠
  唔會並排），開機即同步一次；760px 以下全屏掣收起（撳歌名區一樣開到
  全屏頁），右邊只剩靜音 + 輸出裝置，靜音掣永遠唔會被擠壓 / 切走。

### 1g. 播放仍失敗：CSP 擋住咗 asset 協定（根因已搵到）
- 症狀：診斷顯示 `audio.error code=4`、`Media load rejected by URL
  safety check`、`play() NotSupportedError`，但 `canPlayType flac =
  "probably"`（解碼器本身支援 FLAC），來源是
  `http://asset.localhost/F%3A%5Cikik's%20file\music\FLAC\…`。
- 根因：**CSP，不是路徑**。Tauri 2.13 在 Windows 預設用
  `http://asset.localhost/…`（只有 `use_https_scheme` 先會係 https，
  見 Tauri 官方文件），但 `tauri.conf.json` 的 CSP 只寫咗
  `media-src 'self' asset: https: blob:`——`asset:` 只涵蓋 `asset://`
  協定，`https:` 只涵蓋 https 來源，`http://asset.localhost` 兩邊都
  唔啱，Chromium 直接以 CSP 違規拒播（錯誤訊息就係 URL safety
  check）。封面圖亦同樣被擋。`assetProtocol.scope: ["**"]` 本身冇問題。
- 修正：CSP 的 `media-src` / `img-src` / `connect-src` 全部加入
  `http://asset.localhost`（連同 `https://asset.localhost` 一齊保留，
  以防將來改用 https scheme）。另外澄清返：診斷放大後睇到磁碟機字母
  其實係 `F:`，冇唔見；舊版診斷只顯示來源網址頭 80 字元，長路徑會被
  截斷，容易令人誤會——而家診斷顯示完整來源網址 + 完整檔案路徑 +
  版本（Music Player 1.0.0，Tauri 2.13）。

### 1h. 視窗拉唔郁、頂欄食位、最小化 / 最大化撳唔到（再修）
- 根因有二：(1) `setupTitleBar()` 只在主 script 尾段攞一次 window
  物件，若嗰陣 `window.__TAURI__` 未注入，`w` 就係 null，最小化 /
  最大化永遠撳唔到（關閉行得通只係因為佢走 Rust `quit_app_cmd`）；
  拖動只靠 `.tb-drag` 上的 `data-tauri-drag-region`，若注入時序 /
  WebView2 拖動區註冊唔到，成個視窗就拉唔郁，冇任何後備。
  (2) `#titleBar` 是 `position:fixed` 38px、`z-index: 200`，蓋住
  `#nowOverlay`（`inset:0`）頂部的收起掣 / 歌詞 / 接下來分頁，全部
  喺標題列下面撳唔到。
- 修正：最小化 / 最大化每次撳都重新攞 window，攞唔到就改行 Rust 指令
  （`minimize_window_cmd` / `toggle_maximize_window_cmd`，由 Rust
  直接攞 "main" 視窗）；拖動除咗屬性之外，`mousedown` 拖動區就主動
  呼叫 `startDragging()`（官方 API），雙擊拖動區切換最大化；
  `setupTitleBar()` 可重複呼叫（`__tbBound` 防重綁），`mp-native-ready`
  時再跑一次。拖動區是 `flex:1` 的 `.tb-drag`，即係頂行中間成個空位
  都拉得郁，唔只係細 logo / 標題字；最小化 / 最大化 / 關閉掣喺拖動
  區外面，唔會被食咗。
- 全屏播放頁由標題列下面開始（`body.mp-tauri #nowOverlay{top:var(--tb-h)}`），
  收起掣 / 分頁永遠撳到；主程式亦由標題列下面開始，唔會被蓋住。
- 標題列外觀跟參考圖改靚咗：纖細（34px）、透明融入程式背景（無重
  邊框 / 大 logo 丸），右上角細掣只在懸停先高亮，關閉懸停變紅；下面
  的側欄 / 歌庫 / 底部播放器 / 顏色全部不變，唔係成個 UI 重做。

### 1i. 細視窗再穿版（720px，睇埋片）
- 舊版 ≤760px 側欄摺成 60px 圖示欄，結果得返兩個 icon、成個灰色空盒
  企喺度；底部播放器喺窄窗仍然會擠埋一齊。
- 而家 ≤760px 側欄預設完全收起，主畫面攞盡成個闊度，頂欄漢堡掣開 /
  關側欄抽屜（固定浮層，唔會推開主畫面）；歌庫標題列按鈕會換行 / 縮細，
  唔會被切走；底部播放器永遠單行。由 1280px 拉細到 720×480 都唔會
  有元素穿出邊緣、互相重疊或出現不必要的 scrollbar。

### 1j. 位元率顯示「1 kbps」
- 根因：`library.rs` 將 Lofty 的 `audio_bitrate()`（本身已經係 kbps）
  再除以 1000，~1000 kbps 的 FLAC 變成 1。現直接用返個值，只在
  數值不合理地大（> 20000，即係可能係 bps）時先除以 1000；前端
  `specOf()` / `bitrateOf()` 亦檢查過，冇第二個 /1000。
- 舊庫修正：已存入 SQLite 的 1 kbps 記錄，重開時背景重掃已知資料夾
  會順便修正；唔屬於任何已知資料夾的單首歌，啟動時會逐首將
  `bitrateKbps <= 10` 的重新 upsert 一次——唔會刪庫、唔會重複加歌。

### 1k. 拖放再排錯：診斷代替估（第三輪）
- 用家確認用緊新版（CSP 嗰個 zip，244 KB）拖放仍然完全冇反應——冇
  toast、冇提示、冇歌。經查：Rust `on_window_event` 拖放處理、
  `dragDropEnabled: true`、前端重試式註冊全部喺 code 入面，但
  Tauri 2.13 的拖放事件實際係由 wry 的 WebView2 子視窗拖放控制器
  產生（取代 WebView2 自己的拖放處理），而 tao 頂層視窗的
  `DroppedFile` 事件 Tauri 2.13 係唔會轉發的；一旦控制器注入時序
  出問題，拖放就會喺原生層消失，前端完全唔知。
- 修正：(1) Rust 新增拖放診斷（`get_app_diag_cmd`）：`on_window_event`
  的 Enter / Drop / Leave、前端事件路（`add_dropped_paths_cmd`）
  全部記低時間、路徑數、第一條路徑、處理結果；(2) 前端每 3 秒經
  invoke 輪詢診斷（唔依賴任何事件監聽），顯示喺 Settings → 說明
  「拖放診斷」，Rust 收到拖放但前端事件路冇反應時會補一個 toast；
  (3) 瀏覽器層收到拖放（即係原生路徑未攔截）唔再靜靜吞咗，會彈
  toast + 經 `note_html5_drop_cmd` 寫入診斷，講明未有絕對路徑所以
  加唔到歌；(4) 已在歌庫的資料夾重拖一樣有反應——Rust 回傳的
  `tracks` 包括已存在的歌，前端會 toast「已加入 X 首（新增 0 首）」，
  唔會靜靜哋唔出聲。
- 下次試拖放：如果 Settings → 說明「拖放診斷」有變，即係事件有入到，
  睇埋首條路徑同結果就知邊度斷；如果完全冇變，即係事件根本未入到程式。

### 1l. 媒體鍵再排錯：SMTC 為主，全域快捷鍵為副
- 用家用 Wooting 鍵盤 Fn+K（標準 Windows 媒體鍵
  `VK_MEDIA_PLAY_PAUSE`），撳落去完全冇反應。經查：Rust 的
  `tauri-plugin-global-shortcut` 註冊鏈本身存在（`Code::MediaPlayPause`
  → `VK_MEDIA_PLAY_PAUSE`，經 `RegisterHotKey`），`performance.js`
  的 `media-key` 監聽亦有重試式註冊，`__mpMediaKey` 會直接呼叫
  `togglePlay`——但註冊結果以前用 `let _ =` 吞咗，失敗都唔知；
  而前端 `navigator.mediaSession` 從來冇設 `playbackState`，Windows
  未必當呢個 app 係使用中嘅媒體工作階段，媒體鍵可能派去別處。
- 修正：(1) Rust 每個媒體鍵的註冊結果（已註冊 / 失敗原因）同最後一次
  收到的媒體鍵都記入診斷，喺 Settings → 說明「媒體鍵診斷」睇到；
  (2) 前端補上 `mediaSession.playbackState`（播放時 "playing"、
  暫停時 "paused"，經 `audio` 的 play / pause 事件同步）同 `stop`
  handler，`play / pause / previoustrack / nexttrack / stop` 五個
  handler 齊全，metadata（歌名 / 歌手 / 專輯 / 封面）每首歌更新；
  (3) Rust 全域快捷鍵保留做後備，兩路並行，前景 / 背景 / 最小化
  都應該收到。

### 1m. 迷你播放器改做細橫條
- 跟用家影片右下角的迷你播放器：細橫條，封面喺左、歌名 / 歌手、
  讚好心心、上一首 / 播停 / 下一首，進度線喺頂邊（3px），簡潔，
  唔再係以前的大卡片樣。播停掣係白色圓形（深色主題白底黑圖示，
  淺色主題相反）。
- 迷你視窗淨係可以橫向拉：`tauri.conf.json` 迷你視窗
  `height = minHeight = maxHeight = 64`，闊度 300–640 可拉；
  滑鼠移到橫條上，視窗會由 360 闊向左展開到 560 闊，露出釘住 /
  展開 / 關閉，移開縮返 360（手動拉闊過 380px 就唔自動縮放）。
- 同步不變：迷你視窗仍然只顯示主視窗的 `mp-state`（同一首歌、同一
  進度、同一播停狀態），掣經 `mp-command` 返主視窗執行，新增
  `toggle-like`（迷你讚好掣）。舊的封面模糊背景設定（封面背景 /
  模糊指數 / 不透明度）隨橫條設計移除，因為橫條已經冇封面背景。

### 1n. 透明覆蓋式標題列 + 兩條黑線 + 拖放即時出現 + hover scrollbar

**兩條黑線（圖 2832a666）係咩：** 唔係進度線本身，係全屏播放頁底邊同
底部播放器頂邊之間一條由頁面底色（近黑色）組成嘅罅——舊版 overlay 底邊
用 `bottom: calc(var(--player-h) + … - 1px)`，依賴 JS 量度出嚟嘅播放器高度
貼住播放器頂邊，一旦量度同實際高度差幾個 px，條罅就露咗出嚟，仲要俾粉
紅進度線（本身有 24px 點擊帶，一半懸喺條罅上面）一分為二，睇落就係
「進度線上面一條、下面近心心一條」兩條黑線。修法：`#nowOverlay` 改為
`inset: 0` 貼滿成個視窗（頂到底，連播放器後面都包埋），底邊再唔依賴
`--player-h` 量度；內容改用 `.np-body` 的 `padding-bottom` 嚟避開播放器。
同時刪咗 `#playerBar` 的 `border-top` 同向上陰影（第二條黑線嘅另一來源）。

**透明覆蓋式標題列：** `#titleBar` 已經係透明、無底邊，只加一層極淡嘅由
上而下漸變（深色 `rgba(5,3,16,.38)→透明`，淺色用白）等字喺淺色封面上面
都睇到，唔再係實色條。主畫面背景同全屏播放頁嘅模糊封面背景（`#npBg`）
直接鋪到視窗最頂邊，喺標題列下面透出嚟——舊版
`body.mp-tauri #nowOverlay{top: var(--tb-h)}` 喺頁頂留咗 34px 主畫面空隙
（圖 5c336a21 頂部嗰條就係主畫面歌單行由呢條罅透出嚟），而家 overlay 由
`top: 0` 開始，頁頂控制改用 `.np-top` 的 `padding-top: calc(var(--tb-h) + 10px)`
嚟避開標題列，收起掣 / 歌詞 / 接下來分頁全部撳到。

**拖動：** 拖動區係中間成片空白嘅 `.tb-drag`（flex:1，`data-tauri-drag-region`），
右上角最小化 / 最大化 / 關閉係拖動區外面嘅兄弟元素，仲有 `.tb-nodrag`
標記（`-webkit-app-region: no-drag`）做雙重保障，拖動永遠唔會擋住撳掣。
mousedown 後備：先試 JS `startDragging()`，失敗 / 冇 window 物件就改行 Rust
`start_drag_cmd`（最大化嗰陣會先還原再拖，所以最大化嗰陣撳住頂部一樣拖得郁）。
標題列顯示亦加咗重試：`__TAURI__` 未注入嗰陣每 500ms 再試一次（最多 5 秒），
唔會因為注入時機令標題列一直收起。最小化 / 最大化每次撳都重新攞 window
物件，失敗就改行 Rust 命令（舊修保留）。

**拖放即時出現（唔使手動 refresh）：** 舊版兩路都會即時處理——前端
`tauri://drag-drop` 一收到就經 `add_dropped_paths_cmd` 再掃一次，同時 Rust
`on_window_event` 掃完發 `mp-drop-done`；兩路之間用 `__dropSeen`（500ms）去重。
問題係 `__dropSeen` 係共享嘅——邊路先到都會將簽名寫死，另一路就被當成重複
而丟棄；萬一先到嗰路合併失敗，歌已經寫入 SQLite，但歌單永遠唔更新，要手動
refresh 先見到。新分工：(1) Rust `mp-drop-done` 係主路（Rust 已掃描 + 寫庫，
直接合併，唔再用 `__dropSeen` 去擋）；(2) 前端 `tauri://drag-drop` /
`mp-drop-paths` 收到後唔再即時掃描，只記低 pending，2.5 秒內主路未處理先行
command 後備路；(3) 診斷輪詢（每 3 秒）係最後防線：Rust 記低拖放、但前端
5 秒內完全冇成功合併過，就直接由資料庫重讀。合併嗰陣即時 `renderPlaylist()` +
`renderSidebar()`（歌數即時更新），全屏開緊接下來播放嗰陣亦即時 `renderQueue()`。
「加入歌曲 / 加入整個資料夾」按鈕行同一條合併路，一樣即時出現。

**右邊 scrollbar：** 預設隱藏（thumb 完全透明）；滑鼠移到程式上面，thumb 以幼身
出現（約 4px 可見）；滑鼠再移到 scrollbar 本身上面，變粗（約 8px），`border-width` /
背景色有 .25s 過渡，就係「由幼至粗」嘅動畫。歌詞區 scrollbar 刻意隱藏，唔受影響；
滾輪 / 觸控捲動完全唔變。

### 1o. 中央歌詞資料夾 + 歌詞編輯 / 匯出 + DB 快取（Windows 版）

**中央歌詞資料夾：** 程式啟動嗰陣喺 exe 所在目錄建立 `lyrics` 資料夾
（例如 `D:\Downloads\music-player-windows\lyrics\`）；如果嗰個目錄寫唔入
（例如裝咗去 Program Files），就改用 `%APPDATA%\Music Player\lyrics\` 做後備，
實際用緊邊條路徑會喺「設定 → 說明 → 歌詞資料夾」顯示，等用戶搵到啲檔。
實作：`src-tauri/src/lyrics.rs`（`lyrics_dir()`：先試寫 exe 目錄 / lyrics，
寫唔入先退回後備；`ensure_lyrics_dir()` 喺 `main.rs` 的 `setup` 入面呼叫）。

**檔名防撞：** 一般情況用 `歌手 - 歌名.lrc`（冇歌手就用 `歌名.lrc`），乾淨易搵；
如果嗰個名已經俾另一首同名唔同資料夾嘅歌佔咗，就改用 `歌名__<短 hash>.lrc`，
短 hash 由歌曲完整路徑計出嚟（`DefaultHasher`，確定性），同一條路徑永遠同一個
hash，兩首唔同嘅歌永遠唔會共用一個 `.lrc` 檔。讀取嗰陣按 `歌名__hash` →
`歌手 - 歌名__hash` → `歌手 - 歌名` → `歌名` 的次序試。

**歌詞讀取優先次序：** (1) 中央 `lyrics` 資料夾嘅 `.lrc` → (2) 首歌隔離同名
`.lrc` / `.txt`（舊有行為，保留）→ (3) DB 快取 → (4) 上網搵（LRCLIB）。
中央 `.lrc` 永遠優先，因為嗰度係用戶改過 / 加過時間軸嘅版本。
實作：切歌嗰陣 `resolveTrackLyrics()` 查一次中央檔（每首歌每個 session 一次），
轉去歌詞頁嗰陣亦會補查。

**儲存規則（用戶已定）：上網搵返嚟嘅歌詞唔寫檔**，淨係留喺記憶體顯示；
淨係**編輯過 / 新加 / 匯出**嗰陣，先寫入中央 `.lrc` + DB 快取。
`fetchOnlineLyrics` / `tryOvh` 完全冇改，唔會寫檔、唔會寫 DB。

**編輯歌詞：** 歌詞頁 hover 右邊工具列，「在線搜尋歌詞」「載入歌詞檔案」隔離
有「編輯歌詞」掣。撳入去開編輯器：可以逐行改歌詞文字、改時間戳（`[mm:ss.xx]`）、
撳一行嘅 ⏱ 將時間戳設做而家播緊嘅時間、逐行加新行（包括「在目前時間加入新行」）、
逐行刪除；音樂繼續播，可以播住歌嚟對時間軸（頂部顯示目前播放時間，每 250ms 更新）。
儲存嗰陣寫入中央 `.lrc` + DB 快取，儲存完即刻喺播放器 reload 返新歌詞，唔使重開；
toast 會話返俾用戶知存咗去邊。未有歌詞嘅歌一樣可以喺編輯器入面逐行新加。

**匯出歌詞：** 對於本身已經有自動跳歌詞嘅歌（上網搵返嚟定係同名檔案讀返嚟都得），
歌詞頁有「匯出歌詞」掣（淨係喺有時間戳嘅同步歌詞嗰陣先顯示），撳落去就將而家
顯示緊嘅有時間戳歌詞寫成 `.lrc`，存去中央 `lyrics` 資料夾 + DB 快取，toast 話返
俾用戶知存咗去邊。純文字歌詞（冇時間軸）匯出唔到，撳掣會提示。

**DB 快取：** SQLite `tracks` 表加咗 `lyrics_text` 欄（migration，舊庫唔使刪，
開庫嗰陣自動加欄）。編輯 / 新加 / 匯出嗰陣寫入；讀取嗰陣如果中央 `.lrc` 唔存在，
就用 DB 快取，唔使次次都上網。重掃 / 重新加入永遠唔會覆蓋快取（`upsert_tracks`
刻意唔包 `lyrics_text`，`set_lyrics_cache` 係唯一寫入入口）；背景重掃亦唔會用
同名檔歌詞洗走用戶編輯過（中央 / DB）嘅版本。

**未編輯嗰陣，歌詞顯示、highlight、捲動、原語言優先搜尋全部維持不變。**

### 1p. 設定掣撳唔到 / 頂欄拉唔郁 / 設定唔 save / 清空重現 / scrollbar 黑邊 / 拖放要 refresh（再修，根因已搵到）
上一批聲稱修好晒，但用戶裝咗新版話全部都仲係壞——今次逐項對住現有 code 搵真根因，唔係再套同一招：
- **設定掣撳唔到**：`#titleBar` z-index 200 高過設定視窗（z-index 90），成條 34px 頂帶會擋住設定視窗頂部（設定視窗頂邊只係 3vh，800px 高視窗就係 24px），頂部嘅掣撳落去只會撳到標題列。修法：標題列本身 `pointer-events:none`（拖動區同右上角掣各自開返），設定視窗 z-index 升到 300、歌詞編輯器 310、加入清單面板 290。
- **頂欄拉唔郁**：`doStartDrag()` 先 await `isMaximized()` 回來先叫 `startDragging()`，中間已經過咗 mousedown 手勢時限，WebView2 當咗普通點擊。修法：最大化狀態改用快取（撳最大化 / 視窗大小改變嗰陣更新），mousedown 同步叫 `startDragging()`；標題列唔再等 `__TAURI__` 注入先顯示；最大化圖示唔再用 textContent 換走成個 SVG。
- **設定唔 save（例如音量）**：三重問題。(1) `restoreNativeSettings()` 只喺 `mp-native-ready` 派發先跑，而橋接只喺音樂庫載入成功先派發——載入失敗嗰陣事件永遠唔嚟，`__mpSettingsRestored` 永遠 false，音量之後一路唔 save。修法：橋接載入失敗都派發事件，前端 3 秒後備再試、失敗 1 秒重試最多 10 次。(2) Rust 關閉嗰陣直接 `exit(0)`，beforeunload 未必跑得到，最後改嘅設定寫庫 invoke 未必完成。修法：關閉先發 `app-closing`、等前端 flush 400ms 先 exit；關閉掣先 flush 再等 150ms 先 quit；音量鬆手（change）嗰下即刻寫庫，唔只靠 250ms debounce。(3) 儲存失敗以前靜靜吞咗。而家成功會記低時間 / 次數，失敗會彈 toast + 寫入「設定 → 說明 → 設定儲存」診斷行。
- **清空完重開又出現**：`clear_library()` 只刪 tracks + playlist_tracks，唔刪 `folders` 表，啟動嗰陣背景重掃已知資料夾會將歌全部加返。修法：清空一併刪 folders（已加測試）。
- **scrollbar 黑邊**：`::-webkit-scrollbar{width:10px}` 常駐佔位，透明軌道透出頁面近黑色底色，睇落就係一條長期存在嘅黑邊。修法：預設闊度 0（唔佔位、唔透底色），滑鼠移到可捲區域上面先變 8px 軌道 + 幼 thumb，再移到 thumb 上面變粗（border-width .25s 過渡）。
- **拖放要手動 refresh**：主 script 用 `"use strict"`，`handleDroppedResult` 入面 `__lastHandledDropAt = now` 嗰個變數從來冇 `var` 宣告——嚴格模式下拋 `ReferenceError`，喺 `mergeNativeScan()` 之前就死咗，所以每次拖放都係「Rust 收到、診斷有反應、歌單唔出」，用戶截圖嗰句「收到拖放：1 條路徑」正正係診斷輪詢發嘅 toast，唔係合併路發嘅；輪詢嘅 5 秒後備重讀讀同一個未宣告變數一樣拋錯。修法：正式宣告返個變數；前端 `tauri://drag-drop` 收到即刻行 command 路合併 + 渲染，唔再等 2.5 秒等 Rust `mp-drop-done`（兩路之間用 2 秒簽名去重）。
- **全屏頁捲到背後歌單**：開全屏嗰陣主畫面未鎖捲動。修法：`openNow()` 加 `body.np-open` + `documentElement.style.overflow="hidden"`，收起嗰陣先還原；全屏頁自己嘅歌詞區仍然可以捲。

## 自動更新（v1.0.1 起，GitHub Releases）

倉庫：**https://github.com/ark1k/player**（public，成個公開——code 同 release 都喺呢一個 repo，唔分開私人 code repo + 公開 release repo；repo 名就叫 `player`，唔叫 music-player）。

程式已內置 Tauri updater（`tauri-plugin-updater` v2，公開鑰匙已寫入 `src-tauri/tauri.conf.json`，端點係 `https://github.com/ark1k/player/releases/latest/download/latest.json`）。開機 5 秒後靜默檢查一次，設定 → 說明亦有「檢查更新」掣；有新版會彈 toast，確認後下載安裝並提示重開。歌庫 / 播放清單 / 設定喺 `%APPDATA%\Music Player\`，更新唔會唔見。

**更新器未正式生效住**，要完成以下步驟先得（Token 嗰部分由 Muse 另外同用戶攞，唔喺呢度處理）：
1. 用戶（ark1k）喺 GitHub 開一個叫 `player` 嘅 **public** repo。
2. 將呢個 project 推上去（`git push`）。
3. 喺 repo Settings → Secrets and variables → Actions 加入 `TAURI_SIGNING_PRIVATE_KEY`（私人鑰匙全文，喺工作區 `music-player-windows-updater-private.key`，**千祈唔好公開、唔好放入 repo、唔好喺對話貼出嚟**）同 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（留空）。
4. 打一個版本 tag 再 push（例如 `git tag v1.0.4 && git push origin v1.0.4`），`.github/workflows/release.yml` 會喺 Windows runner 上 build NSIS 安裝程式，發佈去 GitHub Releases，同時產生 updater 要嘅 `latest.json`。
5. **第一次發佈嗰個版本都要人手安裝一次先**（由 Release 下載 NSIS 安裝程式），之後先識自己更新。每次出新版，記得將 `src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`package.json` 嘅版本號一齊加（例如 1.0.3 → 1.0.4），否則更新器唔會認到新版。

**v1.0.3 教訓（2026-12-12）：**v1.0.3 嘅 release 已經成功發佈，入面有 `Music.Player_1.0.3_x64-setup.exe`，但**欠缺 `latest.json`**，更新端點回傳 404，自動更新仍然未生效。成因：`tauri.conf.json` 嘅 `bundle` 未設定 `createUpdaterArtifacts`（Tauri v2 預設 false），build 嗰陣根本冇產生 updater 用嘅 `latest.json` 同簽名檔。v1.0.4 已補返 `"createUpdaterArtifacts": true`，release.yml 亦明確寫咗 `includeUpdaterJson: true`。**v1.0.4 嘅 release 應該要有 3 樣嘢**，打 tag 之後請對照檢查：
- `Music.Player_1.0.4_x64-setup.exe`（NSIS 安裝程式）
- `latest.json`（更新器端點要搵嘅檔案）
- `Music.Player_1.0.4_x64-setup.exe.sig`（安裝程式嘅 minisign 簽名檔）
v1.0.4 嘅 release 一發佈，裝咗 1.0.3 嘅 app 開機檢查就會見到 1.0.4，可以直接更新，唔使再人手安裝。

**本機 build 私人鑰匙錯誤（2026-12-12）：**喺 Windows 跑 `install.bat`，安裝程式已經成功產出（`Finished 1 bundle at: ...\Music Player_1.0.4_x64-setup.exe`），但最後失敗：`A public key has been found, but no private key. Make sure to set TAURI_SIGNING_PRIVATE_KEY`。成因：`tauri.conf.json` 有 updater 公開鑰匙 + `createUpdaterArtifacts: true`，build 會嘗試簽 updater 檔案；但私人鑰匙只係放喺 GitHub Secrets 畀 release workflow 用，**唔會**放喺本機 / repo / install.bat。修法：`install.bat` 而家用 `src-tauri/tauri.local.conf.json`（`{"bundle": {"createUpdaterArtifacts": false}}`）覆寫設定，本機 build 唔再簽 updater 檔案；萬一仍然見到呢句錯但安裝程式已經出咗，install.bat 會檢查 `src-tauri\target\release\bundle\nsis\Music Player_*_x64-setup.exe` 係咪存在，存在就當成功，**直接行嗰個安裝程式就得，唔使再跑多次 install.bat**。GitHub workflow 唔用呢個覆寫，繼續用 secret 簽名，release 先會有 `latest.json` 同 `.sig`。`tauri.conf.json` 嘅公開鑰匙、端點、`createUpdaterArtifacts: true` 全部保留，冇削弱。

端點未設定好 / 未發佈過任何版本嗰陣，更新檢查會優雅失敗：說明頁顯示「尚未設定更新伺服器」，唔會 crash、唔會 hang。

### 2. 封面配對規則（v14–v18，原樣保留）
- 內嵌封面優先。
- **嚴格資料夾範圍**：每條封面規則（釘選 / 專輯名 / 檔名 / 通用）都要求
  `img.folder === track.folder`；資料夾取自圖片相對路徑目錄，無相對路徑時
  取釘住歌曲的資料夾。
- 專輯名圖片只套用同一資料夾內該專輯；通用封面（cover.jpg / folder.jpg 等）
  只套用該資料夾內唯一的專輯；無專輯的單曲只用同檔名圖片，否則無封面。
- 單獨加入的圖片是獨立記錄，各自有自己的 object URL / 唯一 id，不按檔名去重，
  不 revokeObjectURL；兩張同名 cover.jpg 在不同資料夾可共存。

### 3. Discord Rich Presence（原生 RPC）
- `src-tauri/src/discord.rs`：Rust 直接連本機 Discord 桌面版的本地 RPC
  （127.0.0.1:6463–6472），不需要瀏覽器、不需要額外橋接程式。
- 播放 / 暫停 / 切歌時更新，帶歌名、歌手、專輯、進度；沿用設定頁的選項
  （開關、暫停時顯示、隱藏詳細資訊、狀態文字、應用程式名稱、卡片第 1/2/3 行、
  專輯封面、徽章、時間、Client ID）。
- 連接狀態如實回報（已連接 / Discord 未開啟 / 未填 Client ID / 錯誤），絕不假裝成功。

### 4. 系統匣、迷你播放器、全域媒體鍵
- 關閉主視窗 → 縮到系統匣，不結束程式（選單「結束」才真正退出）。
- 系統匣左鍵顯示主視窗、右鍵選單（顯示 / 迷你播放器 / 結束）。
- 迷你播放器是第二個視窗，可拖動、置頂（設定控制）。
- 全域媒體鍵（播放/暫停、上一首、下一首）即使在背景也有效。
- 單一實例：重複啟動只會喚醒已有視窗，不會多開進程。

### 5. 背景省電模式（核心要求）
見 `src/performance.js`（前端）與 `src-tauri/src/perf.rs` / `src-tauri/src/main.rs`（後端）。

### 6. 切歌時全清單閃一下（已修正，Windows 版先行）
- 成因：每次切歌 / 播放 / 暫停都呼叫 `renderPlaylist()`，把整個歌單
  `innerHTML` 清空重建，而每行 `.track-item` 都有 `itemIn` 入場動畫，
  於是全部歌曲同時重播一次淡入，看起來像閃一下。
- 修正（只改 `src/index.html` 的共用前端）：
  * 入場動畫只在歌單第一次填入時播放（`.track-list.fresh` / `#queueList.fresh`），
    其後任何重建都不再逐行淡入；
  * 切歌時不再重建歌單：`loadTrack()` 改為 `updatePlayingRows(old, new)`，
    只原地切換舊歌與新歌兩行的 `active` / `playing` class；
    底部播放器 / 全屏封面 / 歌名 / 進度由 `updateNowPlaying()` 單獨更新，
    封面主色已按每首歌快取，只在封面來源改變時才抽取；
    歌詞只換內容（歌詞行本身無入場動畫）；
    接下來清單只在該頁可見時才重建，否則等切換過去時 `setPane("queue")` 再重建；
  * 播放 / 暫停時只原地切換 `playing` class；讀到時長後只更新該行的
    `.t-dur` 文字，不再全量重建。
- 單擊選取 / 雙擊播放、拖動排序、心心讚好行為不變；加入 / 移除 / 排序 /
  搜尋等結構改變時仍用全量重建（此時無入場動畫，亦不會閃）。
- **注意**：此修正目前只在 Windows 版的 `src/index.html`，網頁版（artifact
  `music-player`）尚未同步，應在之後以 v19 帶回網頁版。

### 7. 播放完全播唔到 + 視窗拉大拉細 UI 唔跟住變（已修正）
- **播放根因**：「加入整個資料夾」用 `<input webkitdirectory>`，只能拿到
  File 物件、沒有磁碟絕對路徑，每首歌的 url 都是 blob URL；WebView2
  播 blob FLAC 會失敗（`loadedmetadata` 永遠不觸發，全部 `--:--`、
  底部 0:00/0:00、`play()` 被拒）。另外 `restoreLibrary()` 只把 Rust
  索引放到 `window.__nativeLibrary`，從來沒有 code 讀它放進 `tracks[]`，
  重開後歌庫根本不會出現。
- **播放修正**：Tauri 下「加入歌曲 / 加入整個資料夾」改走原生對話框
  （Rust `pick_files_cmd` / `pick_folder_cmd`，`tauri-plugin-dialog`），
  拿到絕對路徑後經 Tauri asset 協定（Windows 上是
  `http://asset.localhost/…`——Tauri 2.13 預設用 http，只有
  `use_https_scheme` 先會係 https，`convertFileSrc`）播放磁碟檔案；
  啟動時真正把 Rust 索引載入 `tracks[]`
  （`loadNativeLibraryIntoTracks`），再背景重掃已知資料夾補回資料夾
  封面、內嵌封面與歌詞。Rust 掃描時亦會抽出內嵌封面到
  `%APPDATA%\Music Player\thumbs\`（按歌曲路徑雜湊命名）並回傳
  `cover_path`，同名 .lrc 歌詞一併回傳；資料庫新增
  `sample_rate_hz` / `bit_depth` / `bitrate_kbps` / `cover_path` 欄位
  （舊資料庫自動遷移）。播放失敗時不再只顯示一句通用提示，
  「設定 → 說明 → 播放診斷」會顯示錯誤碼、canPlayType（flac/x-flac/
  ogg/mp3）、來源種類與網址；asset 失敗而該首歌同時有 File 時會試一次
  blob 後備。非 Tauri（瀏覽器）時以上全部不啟用，網頁版流程不變。
- **視窗修正**：`tauri.conf.json` 最小視窗由 900×560 改為 720×480
  （`resizable: true` 不變）；`.app` 的 `max-width:1300px` 改為流式
  `max-width:none; width:100%`，`.np-body` / `.np-top` 的 1280px 上限
  移除；斷點見 1e：1100px 以下側欄收窄至 220px 兼收起音量 slider，
  900px 以下側欄收窄至 190px 兼收起歌詞 / 隊列 / 迷你播放器掣，
  760px 以下側欄摺成圖示欄，底部播放器全程維持單行，歌名截斷；
  500px 以下控制鍵再縮細。歌詞左右並排在 860px 以下已會改為上下
  排列（原有規則保留）。

觸發：視窗最小化、隱藏、失去焦點、縮到系統匣，或分頁隱藏。
背景時：
- **頻譜完全停止**：v17 頻譜本來只在全屏封面頁開住、播放中、可見時才畫
  （~30fps、40 柱）；背景時再加一道閘，預設一律不畫，恢復前景才繼續。
  AudioContext / Analyser 全頁只建立一次，失敗永不重建；暫停時掛起。
- **動畫暫停**：背景漂移、封面旋轉、脈動等 CSS 動畫全部 `animation-play-state: paused`。
- **更新降頻**：歌詞同步 / 進度更新由即時改為每 1 秒；沒有歌詞頁可見時不更新。
- **計時器合併**：停止所有每秒輪詢，只保留一個 5 秒低頻計時器
  （檔案監看 debounce + 資源讀數推送）；前景時也只有 3 個活躍計時器。
- **Discord 節流**：最多每 15 秒更新一次，且只在曲目 / 狀態改變時送
  （discord.rs 與 perf.rs 雙重守則）。
- **封面主色停止抽取**：背景時不跑 48×48 canvas 提取。
- **懶載入**：EQ / 混響 / 頻譜音訊圖只在啟用時建立；歌詞搜尋只在需要時查詢；
  封面縮圖快取上限 200 MB，可一鍵清除（只刪縮圖，不刪歌）。
- **無逐幀開銷**：不做每幀 getComputedStyle / 漸層重建。

「設定 > 效能」頁（書面語，`src/performance.js` 注入）：
省電 / 背景模式開關、後台時停用頻譜、後台時降低更新頻率、
閒置時暫停動畫，以及即時資源讀數（CPU %、記憶體 MB、活躍計時器數，
由 Rust `sysinfo` 提供），另有封面快取大小與清除按鈕。

## 專案結構

```
music-player-windows/
├── README.md                  本檔案
├── BUILD_WINDOWS.md           Windows build 步驟（必讀）
├── package.json               @tauri-apps/cli（前端為靜態檔案，無打包器）
├── src/
│   ├── index.html             v18 前端原樣（已本地化 jsmediatags，見下）
│   ├── tauri-bridge.js        原生橋接：持久化、掃描、Discord、迷你播放器
│   ├── performance.js         效能頁 + 背景省電模式
│   └── vendor/
│       └── jsmediatags.min.js 本地化（原為 cdnjs CDN，離線可用）
└── src-tauri/
    ├── Cargo.toml             Tauri 2 + rusqlite + lofty + notify + sysinfo
    ├── tauri.conf.json        視窗、NSIS 打包、assetProtocol、withGlobalTauri
    ├── build.rs
    ├── icons/                 icon.png / 128x128.png / 32x32.png
    └── src/
        ├── main.rs            視窗、系統匣、媒體鍵、檔案監看、Tauri 指令
        ├── library.rs         遞迴掃描 + 標籤讀取（不複製檔案）
        ├── store.rs           SQLite 索引（%APPDATA%/Music Player/library.db）
        ├── discord.rs         Discord RPC 原生用戶端
        └── perf.rs            背景模式、節流、資源讀數
```

## 離線化說明
v18 前端原本經 CDN 載入 jsmediatags 3.9.5 與 Google Fonts。
本專案已將 jsmediatags 下載到 `src/vendor/jsmediatags.min.js` 並改用本地路徑，
離線亦可讀取標籤。Google Fonts 仍為線上載入，離線時會退回系統字體；
如需完全離線，可將字體檔一併放入 `src/vendor/fonts/` 並改寫 index.html 的
字體連結（README 保留此待辦，不假裝已完成）。

## 已驗證 / 未驗證（誠實記錄）

已驗證（本 Linux 虛擬機）：
- v18 前端經 artifact inspection 確認可原樣重用；匯出的 index.html（286,383 bytes）
  已複製到 `src/index.html`，jsmediatags 已本地化，bridge 腳本已注入。
- `node --check` 通過：`src/tauri-bridge.js`、`src/performance.js`。
- 主腳本語法檢查（抽出 `src/index.html` 內聯腳本，`node --check`）：通過，
  包括切歌閃爍修正（`updatePlayingRows` / `updateRowDuration`）。
- Rust 工具鏈已安裝（cargo 1.100.1）；`cargo check` 在 Linux VM 上**通過**（安裝 GTK/WebKit 系統庫後，只有 6 個 dead-code 警告）。
- `cargo test`：**11 項全部通過**——舊有 6 項（壞 FLAC 掃描、內嵌封面路徑、SQLite 往返 + 遷移、混合拖放絕對路徑、位元率單位、拖放診斷往返）加新 5 項：中央歌詞檔名防撞（同名唔同資料夾）、檔名清理（非法字元 / 冇歌手）、搵唔到中央歌詞、標記擁有權檢查 + 濾走、歌詞 DB 快取寫入且重掃唔會洗走。
- 三項新修（CSP 擋 asset 協定、靜音掣雙圖示、拖放註冊失效）已做 `node --check`（bridge / performance / 抽出的主腳本）與 grep 確認，詳見 §1f / §1g 與拖放一節。

未驗證 / 不能在這裡完成：
- **沒有產出 Windows .exe**：Tauri Windows build 需要 Windows 電腦
  （WebView2、NSIS、MSVC）。本機為 Linux，Tauri 的 Windows 打包（NSIS）
  只能在 Windows 完成；但 Rust 程式碼本身已在 Linux 上通過 `cargo check`，
  核心模組亦通過功能測試（見 BUILD_WINDOWS.md）。
- 沒有真實 FLAC / 圖片 / Discord 桌面版可供測試：掃描、封面配對、
  Discord 連接、媒體鍵、背景資源佔用，必須在 Windows 用真檔案驗證。
- Google Fonts 未本地化（見上）。

## Build 狀態
<!-- 由 build 流程填寫：cargo check / npm run tauri build 的實際結果 -->
- **v1.0.16 歌詞顯示範圍拉到最右 + 長行切邊修（2026-12-13）：** 用戶截圖全屏歌詞長行右邊切邊（「恥」俾裁走），問 hover 係咪同一個範圍，要求顯示範圍拉到最右邊、hover 跟住一齊去。根因：唱緊嗰行 `paintLyricDistances` 用 `scale(1.07)` 以左邊為原點放大，行闊 100% 嗰陣右邊多出 7% 俾 `overflow-x:hidden` 裁走，視窗越闊超出越多。修法：`#paneLyrics .lyric-stage` 負 margin 食返 `.np-body` 右 padding（28px；1100px 以下 20px、700px 以下 12px 同步），歌詞欄貼到視窗最右，hover 觸發本身係 `.lyric-stage` 自動跟住擴展；文字右留白由 `.lyric-box` 32px padding 負責（700px 以下 20px）唔貼邊；工具列 `right:14px`、跟隨掣照舊右下；`.lyric-line` 闊度改 `calc(100%/1.07)` 預留放大空間，放大後啱啱填滿去到最右唔切邊，未唱行換行位置唔跳。全屏歌詞 ui_V1/ui_V2 共用。更新日誌加 1.0.16 條目（最新 3 版展開，1.0.13 收起）。驗證：node --check 三檔全過；幾何模擬 1280/1600/1000/800/640px 唱緊行右邊離視窗邊 32px（窄窗 20px）唔裁切，舊版 1600px 超出 21px；headless Chromium 起唔到（Hatch WebGL domain policy），冇截圖，老實講明。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 歌詞光暈強度 200% + 長度/亮度（2026-12-13）：** 用戶要求光暈 slider 去到 200%，再加光暈長度同亮度。設定 → 歌詞：光暈強度 0–200%（預設 35%，0% 關閃爍）、光暈長度 0–300%（預設 100% = 原本 6/18px 擴散半徑倍率）、光暈亮度 0–200%（預設 100% = 原本明暗，alpha 倍率），附「歌詞亮起預覽」即時預覽行。強度過 80% 加第三層外光暈（36px × 長度），等 200% 唔俾 alpha 上限食晒；預設三值同舊版完全一樣（a1=.385、a2=.158）。三個 slider 經 ui.lyricGlowRange / ui.lyricGlowLength / ui.lyricGlowBright 持久化，開機還原派 input 套用。全屏歌詞 ui_V1/ui_V2 共用。更新日誌 1.0.16 條目已加改善項。驗證：node --check 三檔全過；公式模擬預設/極值/亮度 0 全過。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 切換播放裝置再修（2026-12-13）：** 用戶更新 1.0.15 後 Marcia 封面唔使重新整理已有圖（修復確認），但切換播放裝置唔彈授權都係唔得，清單淨返兩部裝置，要求跟返以前出齊三項（Windows 預設 + 兩部裝置），並問點解其他 player 唔使授權直接換。原因：foobar 等原生播放器自己經 WASAPI 開串流、直接揀 endpoint；本播放器經 WebView2/Chromium 播，裝置名俾咪高峰權限擋、setSinkId 對應唔到原生名，原生改系統預設係繞道。舊版兩個破口（推論，Linux 冇 Windows 裝置重現唔到）：SetDefaultEndpoint 淨設 eConsole+eMultimedia 且回 S_OK 就當成功、失敗 HRESULT 俾前端通用提示吞咗；就算系統預設改咗，WebView2 已開串流可能仲綁舊裝置，applySinkId("") 唔觸發遷移。修法：Rust 先 GetDevice 驗證 endpoint、三個 role（加 eCommunications）全設、等 200ms 讀返預設驗證真係變咗先回成功，失敗回實際預設 id + 各 role HRESULT；前端清單還原三項（Windows 預設喺頂、副題目前預設名、跟隨剔號 + 每部裝置、系統預設嗰部剔號），切換成功強制重載目前歌曲串流保留位置/播放狀態/速度（graph suspend+resume），新串流開喺新裝置；新增「設定 → 診斷 → 播放裝置診斷」行記錄目標、原生結果/HRESULT、遷移情況，失敗 toast 指去嗰行。更新日誌 1.0.16 加修復項。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 日文歌入錯英文詞拒絕（2026-12-13）：** 用戶截圖【木曾】不滅の激情顯示完全唔關事嘅英文 rap 同步詞，要求日文歌出英文詞、對唔上就唔好出；裝置切換先試繞路、唔做原生引擎。根因：v1.0.15 彈性把關「似英文行 >=35% 一律放行當英文段落」，成首英文詞俾當 hook 放行，pickBest 語言扣分俾同步分蓋過。修法：`isRomajiLyrics` 擴展——CJK 標籤（日/中/韓）+ 內容行 >=16（或 >=12 行兼 >=800 拉丁字）+ 拉丁行 >=80%（原文 <20%）+ 同步覆蓋 >=45%（純文字唔用）之下，似英文行 >=35% 即拒絕去下一個來源，同完整拼音轉寫一齊擋；英文 hook 夾原文（原文行 >=20%）、稀疏（<=12 行或 <=350 拉丁字，Galaxy Collapse）、覆蓋唔到半首、英文歌、本地詞照舊接受。快取載入共用同一把關，舊快取錯詞唔再顯示。設定說明同更新日誌 1.0.16 已更新，LYRICS_VERSIONS.md 已記低。驗證：抽真函數模擬 10 項全過；node --check 三檔全過。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 標籤全拉丁日文歌拼音版延後（2026-12-13）：** 用戶截圖 Kien Romance - Nanawoakari 顯示羅馬拼音同步詞，LRCLIB 明明有日文版（17918804 Nanawo Akari）。Live 查證：第一步歌名+歌手「Nanawoakari」只返 2 個拼音候選就停，日文版登記喺空格寫法歌手名下；標籤全拉丁令拼音把關唔觸發、評分仲偏向拉丁。修法：`isFullRomajiLyrics` 唔睇標籤認完整拼音轉寫（英文詞唔誤認）；同一步原文版優先過拼音版（冇拼音候選唔加分，英文歌唔俾翻譯搶）；完整拼音版延後做最後後備、行晒條鏈搵原文版（淨歌名步就有日文版），真係冇先用返拼音；舊在線快取拼音版重新搜尋。模擬 12 項全過（live 候選）。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.15 歌詞偏移上限放寬 ±30 秒（2026-12-13）：** 用戶問偏移（−/+ 0.5 秒）點解上限得 10 秒，揀咗 ±30 秒夠。前端載入同設定兩處 clamp、Rust `set_lyrics_offset` clamp 同測試一齊由 ±10 改 ±30；步進照舊 0.5 秒、重設照舊返 0，逐首記住不變。更新日誌 1.0.15 改善條目已加。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.15 播放裝置免授權切換（2026-12-13）：** 用戶要求完全唔經咪高峰/錄音授權，淨切換聲音輸出。查證：WebView2/Chrome/Edge 冇 selectAudioOutput，enumerateDevices 標籤要麥克風權限，setSinkId 對應裝置名非經咪不可；per-app 路由（SetPersistedDefaultAudioEndpoint）綁 msedgewebview2.exe 會影響其他 WebView2 程式，唔用。改原生 IPolicyConfig::SetDefaultEndpoint（未公開介面，EarTrumpet/SoundSwitch 同類做法，vtable 13）將揀中裝置設做 Windows 預設輸出（eConsole+eMultimedia，唔郁 eCommunications），播放跟預設出聲，完全唔請求麥克風權限（前端 getUserMedia 路徑已移除）。副作用寫明喺清單：成個 Windows 預設一齊改，其他程式跟隨。開機唔自動改系統設定，舊存值清走。失敗如實 toast，唔假裝成功。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.15 設定「更新日誌」頁（2026-12-13）：** 用戶同意喺設定開多頁更新日誌，並揀咗最近幾版展開、舊版疊起撳開先睇（易睇啲，頁面唔會越拉越長）。設定「其他」組（說明、診斷之後）加「更新日誌」頁，ui_V1/ui_V2 共用設定，兩個介面都見到。內容 1.0.3–1.0.15 由新至舊，每版書面語、用戶睇得明嘅改動，按新增／改善／修復（冇嗰類唔出，另有移除）分組，唔寫技術字眼，內容跟 README/BUILD_WINDOWS/git log/LYRICS_VERSIONS.md 實際紀錄，唔作大；1.0.15 條目包括羅馬拼音歌手搜尋、歌詞快取預設開、封面修復、清歌唔跳版面、Galaxy Collapse 稀疏詞豁免同羅馬拼音彈性把關、M4A 載入提示移除、更新日誌本身。最新 3 版（1.0.15/1.0.14/1.0.13）預設展開，舊版摺疊成一行版號+日期，撳版號行展開/收起（grid-template-rows 動畫，跟動畫速度設定，箭咀旋轉，aria-expanded 同步）。驗證：node --check 三檔全過；靜態斷言（13 個版本齊、3 版展開 10 版摺疊、nav+pane 接線）全過；headless Chromium 今次起唔到（Hatch WebGL domain policy 錯誤），冇截圖，老實講明。ui_V1 快照凍結（md5 不變），index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.15 在線歌詞快取改預設開（2026-12-13）：** 用戶要求歌詞 cache 變 default 開（v1.0.11 起原本預設關閉）。`lyricCacheOn` 初值、`bindSwitch("swLyricCache", true, …)` 同開關 `aria-checked` 一齊改做開；還原設定照舊按存值套用——存咗 `ui.swLyricCache=false`（之前明確撳過關閉）嘅用戶開機還原嗰陣會改返關，冇存過選擇 / 新安裝先用新預設開。快取仍然淨存本地 library.db、唔上傳任何嘢，本地 .lrc 優先次序不變，「清除在線歌詞快取」照舊淨清在線嗰啲；設定 → 歌詞說明同設定 → 說明「歌詞來源與操作」文字已更新（書面語，寫明預設開啟）。LYRICS_VERSIONS.md 已記低。驗證：node --check 三檔全過；還原邏輯模擬（未存值→開、存 false→關、存 true→開）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.15 羅馬拼音歌手名後備搜尋（2026-12-13）：** 用戶問日本歌手名係羅馬拼音會唔會搵埋，同意加做後備。之前羅馬拼音淨係轉歌名，歌手名唔轉。而家現有 LRCLIB 步（完整歌名+歌手、淨歌名、括號剝走、空格/黐住後綴清潔、羅馬拼音歌名）都搵唔到先行新步，先去 lrc.cx：取第一個歌手、假名轉羅馬拼音（あやぽんず* → ayaponzu）配清潔歌名搜尋，唔得而歌名有假名再試拼音歌手 + 拼音歌名，兩試都過時長把關（±5 秒）。漢字歌手名冇字典估唔準讀音，唔轉（米津玄師、森羅万象跳過呢步）；漢字夾假名淨剩假名部分（結束バンド → bando，配唔到資料庫嘅 Kessoku Band，屬已知限制）。原本完整歌名搵到啱詞嘅歌唔受影響、唔多發請求（用戶例子 Galaxy Collapse 英文歌名照舊第一步命中）。設定 → 說明「在線搜尋歌詞的原理」已更新（書面語）；LYRICS_VERSIONS.md 已記低。驗證：node --check 三檔全過；抽真函數邏輯模擬 9 項（純假名、第一歌手漢字跳過、拉丁名跳過、漢字名跳過、太短跳過）；live 查 LRCLIB：Galaxy Collapse 淨歌名照舊有同步詞候選。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.15 Marcia 灰封面第二次修 + 中間清歌跳下面（2026-12-13）：** 用戶更新 1.0.14 後回報 Marcia 專輯封面仍然灰、清中間首歌版面跳去下面，兩項舊修法喺 Windows 失敗，重新診斷。封面（推論，Linux 未能重現用戶檔案）：refresh 只重掃已知資料夾同補冇封面嘅歌，DB cover_path 指住舊爛縮圖被當已有封面冇人驗證；灰實心格唔係 fallback，即係載入咗近乎全灰/佔位圖，onerror 唔觸發。而家 refresh/啟動查晒所有 folder 圖、後端 repair_covers_cmd 逐首驗證封面檔（存在/magic/尺寸/截斷，library::validate_cover_file），爛咗重新抽內嵌封面、抽唔到清走 DB 舊路徑（store::set_cover_path 強制寫入，唔再 COALESCE 保留），冇封面路徑亦試抽；前端抽樣像素偵測近乎全灰佔位圖（淨查同 folder 有 cover 圖嗰啲）改用 folder 圖；onerror 覆蓋所有封面表面（行/專輯/底欄/全屏/歌詞/佇列/迷你/播放清單拼圖/Discord 預覽）；診斷行寫明修復數量 + 播緊嗰首來源/原因。清歌跳位：淨還原 scrollTop 數字唔夠，ui_V2 content-visibility 估算高度同真高度唔同令內容移位；改歌曲 id 錨點（畫面頂第一行 id + 偏移，清走就下一首頂上）+ 連續兩幀修正 + overflow-anchor:none，ui_V1/ui_V2 共用。驗證：node --check 全過、cargo test 30 passed 1 ignored（新增 validate_cover_file 測試）、錨點/全灰門檻邏輯模擬全過；Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.15 Galaxy Collapse 歌詞回歸修（2026-12-13）：** 用戶回報 Galaxy Collapse 原本搵到同步歌詞、1.0.14 搵唔返。Live 查證 LRCLIB 只有 Kurokotei 405 秒版、同步詞得 4 句「Somebody scream!」；歌手黒皇帝查 0 候選、淨歌名時長把關本身過到，lrc.cx/lyrics.ovh 冇可用詞。根因係 v1.0.11 羅馬拼音拒絕把關誤殺：歌手/專輯標籤有漢字、歌詞全拉丁字母，4 句英文叫聲俾當完整轉寫拒絕（模擬證實 Kurokotei+拉丁專輯新舊都搵到、黒皇帝/漢字專輯新舊都搵唔到，唔係 v1.0.14 延後邏輯整爛）。修法稀疏豁免：8 行或以下、160 字或以下唔拒絕，完整羅馬拼音版照舊擋；順手 LRCLIB 每步 10 秒、lyrics.ovh 8 秒 timeout，延後後備唔會俾吊住嘅請求拖到永遠唔顯示。回歸模擬 10 項全過、node --check 三檔全過；LYRICS_VERSIONS.md 已記低。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.15 M4A 原生解碼提示靜默（2026-12-13）：** 用戶截圖「正在以原生解碼載入《彼女は旅に出る》…」要求唔使再顯示，播唔到先顯示、診斷出問題字。移除 decodeFallbackPlay 載入 toast，正常原生解碼（ALAC/HE-AAC 等）靜默播放；解碼失敗先彈「播放失敗…原生解碼亦未能播放」提示，診斷行（設定 → 診斷 → 播放診斷）寫明歌曲、codec 同失敗原因。其他載入提示（重新整理/掃描/拖放加入/更新下載）不變。驗證：node --check 三檔全過；靜態確認載入 toast 已移除、失敗 toast + 診斷保留。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.15 羅馬拼音把關放寬彈性（2026-12-13）：** 用戶澄清「總之你彈性啲就得，個『羅馬拼音不如唔用』唔係去到成首歌都係嘅範圍應該接受到」。`isRomajiLyrics` 由舊版「全拉丁 + 超過 8 行/160 字就拒」改做比例判斷，淨係成首歌差唔多都係拼音轉寫先拒絕：內容行 >=16（或 >=12 行兼 >=800 拉丁字）、拉丁行佔 >=80%（原文行 <20%）、拉丁行 >=55% 似拼音音節拼法而似英文行 <35%、同步時間戳覆蓋全曲 >=45%（純文字唔用覆蓋項），全部成立先擋。彈性放行：稀疏/部分（<=12 行或 <=350 拉丁字，含 Galaxy Collapse 4 句叫聲，credit 行唔計）、原文混雜（原文行 >=20%）、英文 hook/段落（似英文行 >=35%）、同步覆蓋唔到半首；英文歌標籤全拉丁照用，本地 .lrc/編輯歌詞唔把關。設定 → 說明「在線搜尋歌詞的原理」已更新（書面語）；LYRICS_VERSIONS.md 已記低。驗證：抽真函數邏輯模擬 13 項全過（完整 romaji 同步/純文字拒絕、全拼音拒絕、稀疏接受、原文混雜接受、英文 hook/全英文接受、英文歌接受、部分覆蓋接受、credit+稀疏接受）；node --check 三檔全過。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.14 封面唔顯示修復（內嵌 + folder cover.jpg，2026-12-13）：** 用戶截圖：ui_V2 Marcia《紅に染まる恋の花》專輯大封面同底欄灰格，folder 入面 4 首 MP3（Windows 縮圖有封面）+ cover.jpg 同一 folder，撳刷新都冇；其他專輯正常。灰格唔係冇封面 fallback（紫色圖示），係有封面 URL 但圖載入唔到。根因鏈：(1) 內嵌封面舊版淨查 primary_tag 第一張圖、信 mime 字串一律寫 .jpg（PNG/BMP 數據入 .jpg 檔 WebView 可能解唔到）、縮圖同大小唔重寫（爛檔負快取）；(2) 前端封面 img 冇 onerror，爛 URL 佔住 tr.cover，「已有封面」令 folder 補封面跳過佢，兩個來源一齊死；(3) 通用 cover.jpg 舊規則要成個 folder 得一張專輯標籤先套用（同人合集/冇專輯標籤全擋）；(4) refresh 補封面簽名快取，簽名冇變成個 folder 跳過唔再配對；(5) folder 路徑 === 嚴格比對，大細楷/斜線唔同配唔到；(6) 釘選封面重開唔還原（bridge 冇傳 pinned_cover）。修法：Rust 查晒所有標籤圖片、優先 CoverFront、逐張驗 magic bytes 認格式（jpg/png/webp/gif/bmp）、縮圖檔名加內容雜湊+暫存改名、cover_diag 寫明失敗原因；前端封面 img error 即清爛封面試 folder cover 補上、通用封面改 foobar 式同 folder 冇內嵌封面嘅歌都套用（嚴格同 folder、內嵌/釘選/專輯名圖優先不變）、refresh 每次照查照配唔俾簽名擋、Windows 路徑正規化比對、釘選封面還原+重掃唔蓋走；新增「設定 → 診斷 → 資料夾封面診斷」顯示查咗幾多 folder/搵到幾多圖/補咗幾多首/失敗原因。驗證：node --check 三檔全過；JS 邏輯模擬 6 項（Marcia 混合專輯+路徑大細楷、子 folder 唔滲、Cover.JPG、專輯名圖優先）；cargo check 過、cargo test 29 passed 1 ignored（含新砌真 ID3v2.3 APIC MP3 抽圖測試、magic bytes 測試）；ui_V1 快照凍結，index-ui-v2 已同步。Windows 真檔案未確認。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.14 清除單歌版面跳位修復（2026-12-13）：** 用戶報一撳清除單歌個版面會跳去其他位，ui_V1 同 ui_V2 都要改。根因：清除單歌（行尾 X 移除出音樂庫 / 從播放清單移除、「…」選單從此播放清單移除 / 從「讚好過的歌曲」移除、讚好清單撳心）觸發 `renderPlaylist()` 將成個列表 innerHTML 清空重建，`.main-col` 捲動容器內容高度一瞬間塌落，瀏覽器將 scrollTop 夾返去頂，捲到幾百首嗰度撳一下就跳返最頂；焦點喺已刪除嘅掣上面亦俾丟返 body，選取緊嗰首被清除時選取消失。修法（共用邏輯，ui_V1 逐行列表同 ui_V2 專輯分組一齊受惠）：同一檢視（同一播放清單 / 全部歌曲 + 同一搜尋字）重建時記低 `.main-col` 捲動位置同焦點所在行，砌完原位還原，焦點落返同一位置嗰行同款掣（清除嗰首冇咗就下一首頂上，preventScroll）；切換檢視 / 改搜尋字照舊由頂開始。選取緊嗰首被清除時選取移去下一首（尾就上一首）。側欄重砌保留側欄捲動；播放清單選擇面板將單歌加入 / 移出時保留面板捲動；歌詞「清除歌詞」後焦點移去工具列第一粒掣，工具列唔再因 focus-within 失效成排收起跳位；歌詞編輯器刪一行保留行列捲動同焦點。播放、目前檢視、選取（除被清除嗰首外）不變。驗證：node --check 三檔全過；選取頂上 / 檢視 key 邏輯模擬全過；ui_V1 快照凍結（md5 不變），index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.14 歌詞準確度改善（2026-12-13）：** 用戶同意實測後三項改善，另加空格後綴歌名解析。47 首 live 實測：同步 91.5%、真啱同步 85.1%，弱點係同人/東方冷門歌靠 lrc.cx 而查詢唔乾淨入錯歌。(1) lrc.cx 查詢清潔化：歌名剝括號/feat./空格後綴、歌手只取第一個、唔傳 album；回傳歌詞語言同歌曲語言唔符（日文歌返中文詞等）硬拒絕去下一來源。Live 驗證：天の邪鬼清潔查詢返啱日文同步詞；上海紅茶館返中文詞俾語言把關擋走；be praying 返 Kesha 英文錯歌俾羅馬拼音把關擋走。(2) 純文字延後：任何一步搵到純文字先留後備、行晒成條鏈搵同步版，冇同步先用返純文字（用戶要最好有動態）。(3) 版本/完整度把關：候選時長差扣分加重（>20 秒扣 50），同步候選加最後時間戳覆蓋率評分（<70% 扣分）；最佳候選時長差 >18 秒或覆蓋 <70% 先留後備試其他來源。(4) 空格後綴歌名：如「月に叢雲花に風 森羅万象Ver」歌名後空格接 cover 歌手名冇括號，完整歌名同括號步搵唔到先剝走後綴（最後一段係歌手名/包含歌手名，或以 Ver/Version/cover/カバー 結尾）再搵，一律時長把關；英文多字歌名（Blue Sky）唔誤剝。(5) 黐住後綴歌名（用戶追加例子「Help me, ERINNNNNN!!森羅万象Ver」，cover 名黐住歌名冇空格）：分得開先剝——標點邊界（!! 之後名字段 + Ver/Version/cover/カバー，保留標點）、尾段等於歌手名 + Ver 標記、淨 Ver 標記黐住 CJK/標點收尾；認唔準（冇標點、尾段唔係歌手名）唔剝名字段。剝走版同空格後綴一樣只做後備步（完整歌名、括號步都搵唔到先行）兼時長把關，原本完整歌名搵到啱詞嘅歌唔受影響、唔會俾原版搶走、唔多發請求。驗證：node --check 三檔全過；抽真函數邏輯模擬 22 項全過（用戶例子、英文唔誤剝、feat.、語言把關、版本/完整度評分、lrc.cx 標籤清潔配對）；黐住後綴另加邏輯模擬 20 項全過（Help me, ERINNNNNN!!森羅万象Ver→Help me, ERINNNNNN!!、空格後綴照舊、歌手名黐住、Whatever/Silver/Veruca 唔誤剝）；live 實測 4 首同人歌（見上）。限制：歌名歌手全漢字冇假名嗰陣分唔到日文定中文，語言把關靠標籤有假名先觸發。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.14 每首歌歌詞先返最一開頭（2026-12-13）：** 用戶要求每首歌有用冇動態（同步）歌詞都好，都去返最一開頭先。新增 `resetLyricsScrollToTop()`：取消上一首未行完嘅平滑捲動 rAF（唔取消會喺重置之後繼續推返舊位置）、`scrollTop` 歸零、`activeLine` 重置。`renderLyrics`（切歌 / 歌詞遲載入）同 `clearLyricsView`（冇歌詞）都先重置，唔留上一首捲動位置；單曲循環、上一首重播目前呢首、隨機佇列頭重播、播完停低、媒體鍵 stop 呢啲唔經 `loadTrack` 嘅重播路徑亦一併重置（舊版單曲循環純文字歌詞會留喺尾段、同步歌詞未到第一句亦唔會捲返頂）。同步歌詞之後跟隨捲動接手：歌啱啱開始未到第一句停喺最頂逐句跟住落；歌詞遲載入 / 中途入歌詞頁先閃一下最頂，跟隨開住先 snap 去唱緊嗰句，跟隨關住停喺最頂俾用戶自己捲；純文字歌詞停喺最頂。`syncLyrics` 喺 `idx < 0`（未到第一句 / seek 返開頭）而跟隨開住嗰陣亦捲返最頂。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.14 歌詞 hover 區域收窄（2026-12-13）：** 用戶截圖圈住歌詞文字區，要求 hover 區域淨係留返係歌詞。之前 `#paneLyrics:hover` 成個全屏歌詞頁都觸發右邊歌詞工具（在線搜尋歌詞 / 載入歌詞檔案 / 編輯歌詞 / 匯出歌詞 / 偏移）同右下角圓形跟隨掣浮現，滑鼠喺左邊封面 / 歌名都會彈。而家觸發收窄到 `#paneLyrics .lyric-stage:hover`（右邊歌詞區）同 `:focus-within` 同理；工具本身喺 `.lyric-stage` 入面，移上工具仍然保持顯示。觸控裝置（hover:none）維持常駐顯示。版本升到 1.0.14；ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.13 右鍵歌曲選單 + 開啟檔案位置修復（2026-12-13）：** 用戶報 1.0.12 對住歌 right click 開唔到選單——根因 `openRowMenu` 定位冇分 atPoint，右鍵嗰陣 anchorBtn 係 null 仍然 `getBoundingClientRect()` 即刻 TypeError，選單 fixed 冇 left/top 落畫面外（同之前排序掣 atPoint bug 同一類）。修法：atPoint 有值貼游標定位，冇先貼「…」掣，近邊翻位唔出界，ui_V1/ui_V2 共用。「開啟檔案位置」淨係開檔案總管唔去到首歌位置——根因 Rust 用 `Command::arg("/select,<path>")`，路徑有空格嗰陣成個參數俾引號包住，explorer 解析唔到 /select。修法：`explorer_select_arg` 砌 `/select,"<path>"`（引號淨包路徑）經 `raw_arg` 原樣傳入，canonicalize 攞絕對路徑、剝走 `\\?\` 前綴、/ 轉 \。驗證：node --check 全過；cargo check --tests 過（9 個既有 warning）；explorer 參數邏輯獨立 rustc 測試（空格/中文/日文/逗號/\\?\ 前綴）全過；Windows 分支 raw_arg Linux 編譯唔到，要 Windows 證明。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.13 介面版本說明縮短 + preview 圖（2026-12-13）：** 用戶截圖圈走 ui_V2 說明中段（「主列表按專輯分組（foobar2000 式），」）刪除，說明改為「第二版介面：專輯標題下左邊大封面、右邊逐首歌曲；點擊專輯標題可選取整張專輯的歌曲。其餘功能與 ui_V1 相同。」設定 → 介面版本每個版本說明框入面、文字下面新一行加 preview 圖（ui_V1 逐行列表 / ui_V2 專輯分組，headless Chromium 用真 app 介面 + 範例專輯渲染，560×350 JPEG data URI 嵌入，顯示闊度上限 400px，唔太大張睇到個樣就得；撳圖即係撳成個選項掣切換版本，冇另外做放大）。驗證：node --check 全過；設定頁截圖確認 preview 喺各自框入面文字下面。版本升到 1.0.13；ui_V1 快照凍結唔覆寫，`index-ui-v2.html` 已同步。**唔好推去 GitHub、唔好打 tag、唔好打包 zip**——parent 問用戶 final confirm 先至一次過處理。
- **v1.0.12 側欄收起 motion + 頂欄字掣放大 + 圖示置中 + 歌詞搜尋括號步 + 純文字自動捲動刪除 + ui_V2 專輯成組拖動 + 排序掣修復 + 撳空白取消選取（2026-12-13）：**
  - **側欄 motion**：跟 YouTube Music 影片，收起 / 展開有平滑過渡——側欄闊度 / padding `transition .32s`，文字標籤淡出並收窄到 0（唔再 `display:none` 即刻消失跳一跳），內容欄跟 flex 平滑變闊；清單行有 content-visibility，1010 首唔逐行重排。動畫速度跟設定 → 外觀「動畫速度」（`applyAnimSpeed` 覆寫 transition-duration）；系統 reduced-motion 照播（同其他動畫一致，設定可以閂動畫）。窄窗抽屜行為不變（media query 重置標籤顯示）。
  - **圖示置中**：用戶截圖收起後圖示偏左。收起狀態每行收窄做 48px 方格、`margin:0 auto` 置中，圖示喺格入面置中；側欄分區改 flex column 置中，`#sidePlaylists` 同「+」掣一併置中。ui_V1 / ui_V2 共用。
  - **頂欄字掣放大到紅線位置**：用戶更正——唔係要一條高空欄，係字同掣本身放大到截圖紅線左右嘅尺度（約原本 1.5 倍）：標題 19px、漢堡圖示 28px、< > 圖示 26px、重新整理圖示 24px、設定齒輪 27px、最小化/最大化/關閉圖示 18px，掣闊度同步加大（52–56px）。條欄只加高到啱啱容納放大內容（`--tb-h` 34→46px），內容頂距跟變數自動調整，全部垂直置中、唔溢出唔裁切；拖動區、no-drag 掣照舊，ui_V1/ui_V2 共用。
  - **排序掣撳唔到修復**：`openSortMenu` 引用咗未宣告嘅 `atPoint`（由 `openRowMenu` 複製漏改），撳「順序」掣即刻 ReferenceError，選單開咗但定位唔到（ui_V2 分組列表長，選單落畫面外，睇落就係撳唔到）。修走 atPoint 分支，貼掣定位；`.panel-head` 加 `position:relative;z-index:5` 保證喺分組列表之上。
  - **歌詞搜尋括號步**：搜尋鏈加一步——完整歌名兩步（歌名+歌手、淨歌名）搵唔到，先用 `stripBracketTitle` 剝走 `()`/`（）`/`[]`/`【】` 內容（(feat. …)、[48-24]、(EP) 等）再向 LRCLIB 搵（有歌手就歌名+歌手，冇歌手過時長把關），之後先羅馬拼音步、lrc.cx、lyrics.ovh。完整歌名優先，唔俾剝走版搶先入錯 (Live)/(Remix) 版；顯示歌名不變。設定 → 說明歌詞原理已更新。
  - **純文字自動捲動刪除**：用戶決定放棄呢個功能——設定 → 歌詞「純文字歌詞自動捲動」開關、速度 slider、捲動 code（rAF 插值 / 手動暫停 / seek 同步）全部移除。右下角圓形 hover 掣保留，改畀同步歌詞用（`btnLyricFollow`）：只喺同步歌詞顯示，開 = 跟隨唱緊嗰句自動捲動，關 = 自由捲動唔俾拉返去目前句（高亮照更新，`syncLyrics` 關閉嗰陣跳過 `animateLyricScroll`），狀態經 `player.lyric_follow` 持久化，撳開返即刻 snap 去目前句。
  - **ui_V2 專輯標題成組拖動**：自訂順序下拖專輯標題，成張專輯一齊搬位（FLIP 式其他組讓開，組高度不一都計啱落點）；7px 門檻分開 click（全選）同 drag，拖完抑制 click 唔誤觸全選。非自訂順序唔俾拖（同單曲規則，撳標題全選照舊）；搜尋過濾緊只搬顯示緊嘅歌。次序持久化：播放清單經 `playlist_tracks`；全部歌曲新增 `tracks.sort_order` 欄 + `save_library_order_cmd`（舊版全部歌曲拖單曲只改記憶體、重開打回原形，今次連單曲拖動一併持久化），`load_tracks` 按 `sort_order` 排返、未排過嘅跟路徑，重掃 upsert 唔掂呢欄。
  - **撳空白取消選取**：ui_V1 / ui_V2 主列表撳空白位（歌與歌之間、列表底、專輯組之間）清走單選 + 多選（`clearSelection`）；撳歌 / 專輯標題 / 掣 / 輸入框唔受影響，右鍵唔觸發，拖動完嗰下 click 唔觸發。
  - 驗證：node --check（主 script / tauri-bridge / performance）全過；邏輯模擬 15 項斷言（括號剝走 6 例、專輯成組搬位 2 例、靜態檢查：純文字捲動 code 已刪、跟隨掣、頂欄字掣放大到紅線尺度（欄高 46px 啱啱容納）、圖示置中、側欄 transition、排序選單冇 atPoint、專輯拖動接線、次序持久化接線）全過；`cargo check --tests` 過（9 個既有 warning），新 Rust 測試 `library_order_persists` 實際運行通過。Windows 實際 motion / 拖動手感要用戶證明。版本升到 1.0.12；`ui-versions/index-ui-v1.html` 凍結唔覆寫，`index-ui-v2.html` 已同步。**唔好推去 GitHub、唔好打 tag**——parent 問用戶確認冇嘢再加先至一次過 upload。
- **v1.0.11 M4A 原生解碼後備（2026-12-13）：** 用戶 v1.0.9 診斷截圖：源流懷古.m4a 經 blob(audio/mp4) 播放（1.0.9 MIME 修復已生效）仍然 audio.error code=4、DEMUXER_ERROR_NO_SUPPORTED_STREAMS——即係串流 codec 本身 Chromium 解唔到，唔係 MIME 問題。canPlayType AAC(mp4a.40.2)="probably" 只代表 AAC-LC 支援；檔案實際 codec 可能係 ALAC（檔案喺 FLAC 資料夾入面，東方同人無損 rip 好常見）或者 HE-AAC / xHE-AAC / AAC-LD/ELD / Opus 入 MP4 容器，其他播放器（foobar 等）有齊解碼器先至播到。
  - **codec 偵測**：新增 `src-tauri/src/decode.rs` 直接 parse MP4 box（moov/trak/mdia/minf/stbl/stsd entry + esds objectTypeIndication / AudioSpecificConfig audioObjectType），講得出實際 codec（ALAC / AAC-LC / HE-AAC / HE-AACv2 / xHE-AAC / ER AAC-LD/ELD / Opus / FLAC-in-MP4 / E-AC-3 等），寫入播放診斷「檔案 codec」行，唔使再估。只讀頭尾各最多 8MB。
  - **原生解碼**：播 M4A/MP4 前先偵測 codec，Chromium 唔支援就直接行原生解碼，唔使等失敗一次；其他格式播放失敗（錯誤碼 4 / NotSupportedError）亦會自動後備一次。解碼用 Symphonia 0.6（純 Rust，features: isomp4/aac/alac/flac/mp3；支援 AAC-LC、ALAC、FLAC、MP3、Vorbis；唔支援 Opus / HE-AAC SBR-PS / xHE-AAC——嗰啲會如實報錯並喺診斷顯示 codec）。解碼成 24-bit PCM WAV 快取（%APPDATA%/Music Player/decode-cache/，路徑+大小+修改時間做 key，原子換名，中途失敗唔留半個快取），前端經 asset 協定播快取檔——seek、時長、EQ graph、媒體鍵全部照舊（播嘅仍然係同一個 audio 元素）。解碼放 spawn_blocking 唔阻塞 UI，開始嗰陣 toast 提示。時長上限 45 分鐘（24-bit 立體聲快取已經好大），超過就拒絕並講明。原檔絕不修改。
  - 驗證：`cargo test` codec 偵測 5 項（合成 MP4：ALAC / AAC-LC / HE-AAC / Opus / 非 MP4）全過；ffmpeg 生成真 ALAC 同 AAC-LC M4A 手動解碼測試（ignored test）——ALAC 正確偵測 supported=false 並解碼出 44.1kHz 立體聲 24-bit WAV（ffprobe 確認 pcm_s24le、時長正確），AAC-LC 偵測 supported=true。node --check 全過。WebView2 實際播放要 Windows 證明。
  - 版本升到 1.0.11。`ui-versions/index-ui-v1.html` 快照已同步。**唔好推去 GitHub、唔好打 tag**——parent 問用戶確認冇嘢再加先至一次過 upload。
  - **同時選中兩首修復（同屬 v1.0.11）**：用戶截圖兩行同時有粉紅框（上面單擊選中、下面播放中）。根因：`loadTrack`（自動下一首 / 下一首掣 / 媒體鍵 / 播放清單播放全部經佢）直接 `selected = i` 改變數，冇更新畫面；`markSelected` 舊版又淨係移除「上一個 selected」嗰一行，於是切歌前選中嗰行嘅框留低，之後再單擊另一首就變成兩行同時有框。修法：`loadTrack` 改經 `selectTrack(i)` 同步畫面；`markSelected` 改為清走任何唔係目前 selected 嘅殘留 `.selected`（只查帶住 class 嘅行，唔掃 1010 行），保證主清單永遠得一行選取框；`updatePlayingRows` 同樣防禦性清走殘留 `active`/`playing`。播放中嗰行本身冇粉紅框（得深色底 + 粉紅歌名 + 均衡器圖示），同選取框分得開，唔使改 ui_V1 樣式。Ctrl/Shift 多選（`multi-selected`）不受影響。驗證：邏輯模擬重現舊 bug（單擊 → 自動切歌 → 再單擊 = 兩行）同新版斷言（逐首單擊、雙擊播放後單擊另一首、自動連播，永遠一行）全過；node --check 全過。Windows 實際點擊要用戶證明。
  - **ui_V2 專輯分組 + 可收起側欄 + 頂欄導航（同屬 v1.0.11）**：用戶要求 ui_v2 跟 foobar2000 專輯分組圖（專輯標題行、大封面左、逐首歌右，撳專輯 title 全選成張專輯），同埋左邊音樂庫跟 YouTube Music 桌面版咁收起、內容直通到頂、頂欄加返上一頁/去下一頁、重新整理掣搬去設定左邊（次序 < > 重新整理 設定），第 2 點試套用埋 ui_V1。做法：`UI_VERSIONS` 加 ui_V2（預設仍然 ui_V1，唔強制轉，設定 → 介面版本切換即時重繪、經 `player.ui_version` 持久化）；ui_V2 主列表按專輯（+資料夾/歌手防同名專輯撈埋）分組，組次序跟顯示次序首次出現、組內跟顯示次序，冇專輯標籤入「未知專輯」組；專輯標題行「歌手 – 專輯」+ 首數，撳一下成組入多選（`multiSelIds`，成批加入播放清單/佇列照用，`refreshAllMultiRows` 改掃 `li[data-tidx]` 兼容分組 DOM）；左邊 200px 大封面（窄窗自動縮細）（組內第一張有封面嘅，冇就漸層 fallback，lazy load），右邊逐首序號/歌名/歌手/格式/時長，心心/X/… 照舊，單擊選歌/雙擊播放不變；排序/搜尋/播放清單/讚好/隨機佇列照行（分組只係顯示，播放次序跟 `viewOrder()`；搜尋只顯示符合嘅歌，專輯全選只選顯示緊嗰啲；拖動改次序組內照行、跨組唔支援）。側欄收起同頂欄導航 ui_V1/ui_V2 共用（試套用 v1 成功，唔使退返 v2-only）：漢堡掣闊窗收起側欄做 74px 圖示欄（封面/圖示保留，名/首數/標題收起，hover 有 tooltip）/展開，狀態存 `player.sidebar_collapsed`，收起嗰陣內容頂距收窄直通到頂；窄窗（<=760px）維持抽屜。頂欄右邊次序 < > 重新整理 設定（之後先係最小化/最大化/關閉），導航歷史記錄主列表（全部歌曲/播放清單）/設定/全屏頁（封面/歌詞/接下來播放），連續相同去重、套用期間唔重複記錄、掣按位置 disable；滑鼠側鍵 M4/M5（button 3/4）同 < > 同一套導航（mouseup 觸發一次，mousedown/auxclick preventDefault 擋 WebView2 預設前進後退，唔同左鍵點擊/拖動/選取衝突）。Windows 版重新整理搬去頂欄，列表嗰個收起唔重複（網頁版冇標題列保留列表嗰個）；F5 照原本 reload。ui_V1 快照由而家起凍結（`ui-versions/index-ui-v1.html` 唔再覆寫），新增 `ui-versions/index-ui-v2.html` 快照，`ui-versions/README.md` 已更新。驗證：node --check（主 script/tauri-bridge/performance）全過；邏輯模擬 12 項斷言（分組：同專輯同資料夾合組、唔同資料夾分開、未知專輯合組、全選成組；導航：去重、前後行、截斷前進棧；滑鼠鍵映射）全過；靜態斷言（ui_V2 登記、預設 v1、頂欄次序、M4/M5、側欄持久化）全過。Windows 實際版面/點擊/側鍵要用戶證明。
- **v1.0.10 清除咗嘅歌 refresh / 重開又出現（2026-12-12）：**
  - **根因**：喺全部歌曲撳 X 移除一首歌，舊版只刪 SQLite 索引列，首歌所屬資料夾照樣登記喺 `folders` 表；啟動 / refresh 嗰陣前端會背景重掃全部已知資料夾（`loadNativeLibraryIntoTracks` → `scan_folder_cmd` → upsert + 前端合併），重掃見到個檔仲喺度，就將用戶清除咗嘅歌原封不動加返入庫同畫面。單曲同資料夾入面嘅歌都中招（單曲只要所屬資料夾曾經登記過就一樣）。同之前「清空完重開又出現」（冇刪 folders）係同一類問題，今次係逐首版。
  - **修法**：新增 `excluded_paths` 表。`delete_track`（全部歌曲 X 移除）除咗刪索引同清出所有播放清單，仲將路徑記入排除表；背景重掃（`explicit=false`）upsert 嗰陣跳過排除路徑，`scan_folder_cmd` 亦先喺 Rust 側將排除嘅歌由掃描結果濾走，前端合併唔會見到佢哋。排除清單一次過載入 HashSet，1010 首重掃唔會逐首查 DB。寫歌詞快取都唔可以令已移除嘅歌復活（`set_lyrics_cache` 見到排除路徑直接唔建列）。
  - **主動再加要得**：用戶撳「加入歌曲」/「加入整個資料夾」或者拖放檔案 / 資料夾入嚟係主動加入（`explicit=true`），會清走嗰啲路徑嘅排除記錄、照常入庫——想攞返首歌唔使等。清空音樂庫會連排除記錄一併清走（重新開始，之後主動加入唔受舊記錄擋）。
  - **播放清單移除唔受影響**：「從此播放清單移除」同喺播放清單畫面撳 X 只係移出嗰個清單，首歌照留喺全部歌曲，唔寫排除記錄。喺全部歌曲移除嘅歌會同步清出所有播放清單（`playlist_tracks` 一併刪），唔會令清單留低死連結或者將首歌帶返出嚟。
  - **lrc.cx 後備歌詞來源（同屬 v1.0.10）**：LRCLIB 三步（歌名+歌手 → 淨歌名時長把關 → 羅馬拼音時長把關）都搵唔到，先至向 lrc.cx 公開接口 `GET https://api.lrc.cx/lyrics?title=&artist=&album=` 搜尋（酷狗 / 聚合來源，中文 / 日文歌覆蓋較好，唔使 API key），最後先至 lyrics.ovh 純文字。官方講明公開接口可能慢同唔完全準，所以只做後備唔做第一來源；用戶唔想自己維護非官方來源接口，用公開接口就係上游改嘢由佢哋嗰邊修，服務停咗都只係呢步靜靜地失敗跳去 lyrics.ovh。入錯歌保護：要有歌名+歌手先查、結果太短唔接受、HTML/JSON 錯誤頁唔接受、[ti:]/[ar:] 標籤明顯唔對應唔接受、最後一句時間同本曲時長差太遠唔接受；8 秒 timeout；冇時間戳嘅夠長純文字當純文字歌詞顯示。CSP connect-src 已加 https://api.lrc.cx。上網歌詞照舊唔寫檔唔寫 DB。冇加 NetEase / YouTube Music / Genius 等非官方來源（用戶明確唔要嗰種維護負擔）。
  - **播放裝置讀 Windows 系統裝置（同屬 v1.0.10）**：舊版播放裝置清單淨係用 WebView2 `enumerateDevices`，冇麥克風權限嗰陣標籤多數空白，得「此裝置 / 輸出裝置 1」假名。而家原生模式先經 Rust WASAPI MMDevice 原生列舉（`src-tauri/src/audio_devices.rs`，raw COM FFI 唔加新 crate；`EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)` + `GetDefaultAudioEndpoint`，讀 `PKEY_Device_FriendlyName`）攞系統實際連接緊嘅播放裝置真名同預設標記，清單第一行「Windows 預設」連預設裝置名，下面逐部真名、揀緊嗰部打剔，每次開清單重新列舉（插拔即見）。實際切換仍然係 `setSinkId`（`<audio>` + Web Audio graph 一齊套用），靠名稱對應返 `enumerateDevices` 嘅 deviceId（原生 endpoint id 同 WebView2 deviceId 係兩套 id）。WebView2 標籤空白（未授權麥克風）嗰陣對應唔到，清單照列真名並提供「授權讀取裝置名稱」掣——用戶主動撳先至請求權限，拎到即刻停音軌唔錄音，唔靜靜地要求；未授權之前撳裝置會如實提示，唔假裝切換成功。揀咗嘅裝置經 `player.output_device` 存入 SQLite，重開自動套用，裝置唔見咗退返 Windows 預設。原生列舉失敗 / 非 Windows / 網頁版退返舊版 `enumerateDevices` 清單，行為同以前一樣（用戶講明唔得就變返原本，唔出半桶水）。限制：Windows-only COM code 喺 Linux VM 編譯唔到（已用 cfg 替換副本強制 typecheck Windows 分支 + Linux `cargo check` 過非 Windows stub），真裝置列舉同切換要 Windows 證明。
  - **播放 / 聲音 / EQ 設定全面排查（同屬 v1.0.10）**：逐個控制追 UI → 狀態 → 音效 graph → 儲存 → 還原，搵到同修好：(1) 無縫播放係死掣（`gaplessOn` 冇任何地方讀過）——而家開住會預先載入下一首（跟手動佇列 / 隨機佇列 / 顯示次序，M4A blob 路徑唔預載），切歌空隙大幅縮短；(2) 淡入淡出同略過結尾靜音開掣嗰陣唔建立 audio graph，graph 未建嗰陣完全冇效果——而家開掣即建 graph，建立失敗彈 toast 唔再靜靜地變死掣；(3) 播放速度 / 移調切歌就變返 1×（換 src 嗰陣瀏覽器將 playbackRate 重置做 defaultPlaybackRate）——兩個一齊設，跨歌保留；拉速度 slider 自動開埋播放速度掣；(4) 移調俾預設開住嘅保持音高抵消晒、點拉都唔變聲——移調唔係 0 嗰陣強制唔保持音高；(5) 混響空間還原 / graph 建立前改都唔見咗（graph 建立硬編碼 Room）——選擇記入 `roomSizeName`，建立嗰陣用返；閂混響嗰陣 convolver 入口出口一齊斷線，唔再白食 audio thread；(6) 音量正常化同防止削波共用同一組壓縮參數、冇 makeup gain，細聲歌冇推高、聽落好似冇開——而家正常化 = 溫和壓縮（-24dB / ratio 4）+ 約 +5dB makeup gain，防止削波 = limiter 式壓縮（-3dB / ratio 12）+ 按 EQ 最大增強量衰減（跟返說明文字，舊版冇做），新增 makeupGain 節點串喺 compressor 之後；(7) EQ 預設揀完唔寫 band 數值，還原嗰陣舊 band 覆寫預設再標做「自訂」——預設即寫 `player.eq_bands`，還原嗰陣 band 同預設吻合就顯示返預設名；親手拉 band / 揀預設自動開埋均衡器掣；(8) 保持螢幕開啟俾系統自動釋放之後唔會再申請——釋放嗰陣清參照、視窗返前景重新申請。自動播放、音量鏡像、頻譜排查確認原本正常，冇改。驗證：node --check 全過；抽出真 `updateComp` / `applySpeed` 邏輯模擬 14 項斷言全過（正常化 / 防削波 / 兩者齊開增益、速度跨歌保留、移調真係移音高、graph 接線）。WebView2 實際聽感要 Windows 證明。
  - **迷你視窗跟影片下面嗰張卡重做（同屬 v1.0.10）**：用戶影片上面嗰條係我哋嘅迷你視窗，淨係得封面同歌名，控制掣唔見晒——根因係「自動隱藏控制項」預設開，迷你視窗自己嗰份 `miniAutoHide` 又冇同主視窗設定同步，控制長期透明；hover 仲會將視窗由 360 闊展開到 560 再移位，移開縮返，來回改大小位置令畫面跳、好似兩層重疊。而家跟影片下面嗰張卡：左邊大封面（78px）、右邊歌名/歌手喺上、控制行喺下（讚好 / 上一首 / 白色圓形播停 / 下一首 / 音量，唔加 dislike），進度線喺底部並本地插值唔一格格跳；控制永遠顯示（自動隱藏設定同 code 一併移除）；hover 淨係右上角浮出釘選 / 展開 / 關閉小黑框（overlay，唔佔版面），視窗大小位置永遠唔郁，成個迷你永遠一層。高度鎖死 104px（`tauri.conf.json` height = minHeight = maxHeight = 104，闊 340–640 橫向 resize only），成張卡除按鈕外都係拖動區。音量掣經 `toggle-mute` mp-command 同主視窗靜音同步，`mp-state` 加 `muted` 欄。開迷你收起主視窗、展開/關閉返主視窗、讚好/播停/轉歌同步照舊。
  - 版本升到 1.0.10（`tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / `package.json` / `src/index.html` 版本字串）。`ui-versions/index-ui-v1.html` 快照已同步（UI 改動仍然列入 ui_V1；功能改動所有 UI 版本同時生效）。**唔好推去 GitHub、唔好打 tag**——parent 問用戶確認冇嘢再加先至一次過 upload。
- **v1.0.9 追加：背景換唔到真正根因 / 收起掣直返主頁 / M4A 播放（2026-12-12）：**
  - **背景顏色 / 自訂圖片都換唔到**：真正根因唔係狀態機，而係 v1.0.6 修右邊黑 bar 嗰陣加嘅 `html,body{background:#120826}`——body 嘅不透明底色喺繪製次序上畫喺負 z-index 嘅 `#bgLayer`（z:-2）之上，成層背景俾蓋住，揀咩 preset / 純色 / 自訂圖都只係改咗俾蓋住嗰層，所以用戶見到「得返預設同白色用到」（預設色接近 body 色；白色行 `body.light` 改咗 body 色）。修法：底色只留喺 html（畫布後備，防黑 bar），body 改透明；`renderBg()` 同步將 html 底色改做目前背景基底色（preset 加 `base` 欄），未覆蓋嘅邊都唔係黑。設定 → 診斷加「背景狀態」行（目前模式 / 預設名 / 圖片路徑 / 最近一次套用或失敗結果），再出事可以截圖對照。
  - **右下角收起掣一撳直返主頁**：舊版 `toggleNow("cover")` 喺開住歌詞 / 接下來播放嗰陣會先切返封面頁，要撳多下先收起。改做一撳直接 `closeNow()` 返主頁，無論開住邊個分頁都一樣；未開全屏嗰陣一撳開封面頁。底部歌曲資訊點擊同左上收起 chevron 行為一致。
  - **M4A 播唔到**：副檔名冇俾過濾（掃描 / 對話框 / 拖放都收 .m4a），根因係 Tauri asset 協定用 infer magic bytes 判斷 content-type，M4A 品牌檔案 serve 做非標準 MIME `audio/m4a`，Chromium 唔認（canPlayType 回空）就拒播，AAC 編碼都一樣。修法：原生模式播 M4A / AAC / MP4 音檔嗰陣，先經 asset 網址 fetch 成個檔，再用正確 MIME（`audio/mp4` / `audio/aac`）包成 blob 播放（切歌競態用 load 序號守住）。ALAC 編碼 M4A Chromium 本身解唔到，錯誤提示會講明可能係 ALAC，播放診斷行加埋 audio/mp4、audio/m4a、AAC、ALAC 嘅 canPlayType 結果方便截圖。
- **v1.0.9 歌曲列表排序（2026-12-12）：**
  - **五種排序**：列表右上方加咗排序掣（顯示目前排序名），撳開文字選單揀：自訂順序（預設，即以前嘅次序——全部歌曲跟檔案路徑 / 加入次序、播放清單跟加入 / 拖動次序，完全唔變）、最近新增（最新加入排最前）、歌名、歌手、專輯（冇歌手 / 專輯標籤嘅排最後；文字比較數字感知，Track 2 < Track 10；同值保留自訂順序，穩定唔跳）。全域一個選擇（唔分清單），經 `player.sort_mode` 存入 SQLite，重開保留；唔識嘅值退返自訂順序。
  - **播放跟顯示次序**：排序喺 `viewOrder()` 統一處理，render、搜尋過濾、多選 Shift 範圍都跟排序後次序；播放次序 `baseOrderIds()` 由 `viewOrder()` 嚟，所以下一首 / 上一首 / 接下來播放跟顯示次序，開隨機就以目前顯示列表洗牌。目前歌曲唔喺睇緊清單嗰陣，成個歌庫次序亦照跟目前排序。拖動改次序只喺自訂順序先可用（其他排序 `attachRowDrag` 直接唔啟動，避免拖完唔跟住變以為壞咗）。1010 首 sort 一次好平，唔加快取、唔重載封面。
  - **加入時間（最近新增）**：`tracks` 表加 `added_at` 欄（Unix 毫秒）。淨係首次入庫嗰陣寫入（upsert 冇俾值就用而家時間），ON CONFLICT 更新清單唔含佢——重掃 / 背景重掃絕對唔覆蓋，唔會令全部歌變成最近新增（同 `lyrics_text`、`pinned_cover` 同一原則）。舊庫遷移：`ALTER TABLE` 加欄後，用 `updated_at`（淨係首次入庫由 DEFAULT 寫入、之後冇人掂過，即首次加入時間，秒）乘 1000 補返；同一秒入庫嘅歌時間相同，排序以自訂順序穩定排。前端：DB 還原經 bridge 傳 `addedAt`；新掃描 / 新加入嘅歌 meta 未必有加入時間，merge 嗰陣用而家時間補，令新歌即刻喺「最近新增」排最前；已有歌嘅加入時間永遠唔覆寫。網頁式加入（拖放檔案）同樣即時記低加入時間。
  - 版本升到 1.0.9（`tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / `package.json` / `src/index.html` 版本字串）。`ui-versions/index-ui-v1.html` 快照已同步（UI 改動仍然列入 ui_V1，等用戶確認 v2 先至停）。**唔好推去 GitHub、唔好打 tag**——parent 問用戶確認冇嘢再加先至一次過 upload。
- **v1.0.8 背景主題 / 自訂背景圖修復 + 羅馬拼音歌詞搜尋（2026-12-12）：**
  - **背景主題得返預設同白色用到**：背景狀態舊版散落幾處互相覆寫——`bgImageUrl` 全域變數、`applyBg(css, theme)` 參數、`#bgColor` input handler、「純色背景」開關（閂嗰陣永遠跳返預設星夜紫）、還原流程靠 `ui.*` 事件派發順序（`ui.bgColor` 還原派發 input 會搶 mode）。之前用過自訂圖 / 純色之後再揀 preset，狀態一亂背景就唔跟住變。修法：單一狀態機 `bgState`（mode = preset / color / image 三選一）做唯一真相，`renderBg()` 按 mode 一次過設定 `#bgLayer` 全部 background longhand（image / color / size / position / repeat，唔再 shorthand / longhand 混用互相重置），同步更新 preset 選中圈同純色開關顯示；`selectBgPreset` / `selectBgColor` / `commitBgImage` 係唯一改狀態入口，即刻生效 + 寫庫；還原流程按存低設定一次過決定 mode（`player.bg_image` > `player.theme_preset >= 0` > `-1` 自訂純色），唔再靠事件順序；移除圖片退返之前揀過嘅 preset，唔再永遠跳返預設。任何次序切換 preset / 純色 / 圖片都以最後一次選擇為準，重開保留。
  - **自訂背景圖用唔到 / 換圖要先移除**：`background.rs` 舊版永遠寫同一個 `custom-bg.<ext>`，換圖嗰陣路徑同 asset URL 完全唔變，WebView2 cache 住舊圖、style 賦值同一字串唔觸發重繪，要先撳「移除圖片」先換到。修法：每次儲存用唯一檔名 `custom-bg-<毫秒時間戳>.<ext>`，新圖寫好先刪舊圖；格式改用 magic bytes 認（唔再淨係信 MIME，損壞 / 假圖片會被拒絕、唔會刪走舊背景圖）；前端 `commitBgImage` 先 probe 載入成功先 commit 狀態同寫庫，失敗保留原本背景並彈 toast。直接揀另一張圖就直接換，唔使先移除；重開經 `player.bg_image` 還原。
  - **羅馬拼音歌詞搜尋（第三步）**：LRCLIB 有啲日文歌淨係用羅馬拼音 / 英文名登記，用原名兩步都搵唔到。加第三步：歌名有假名嗰陣將假名轉 Hepburn 羅馬拼音（拗音、促音、長音記號處理齊；漢字讀法冇字典估唔準，直接剔走）再向 LRCLIB 搵，一樣過時長把關（差約 5 秒內先接受，時長未知全部唔接受），冇假名就跳過；原語言優先評分照舊，lyrics.ovh 仍然係最後後備，上網歌詞照舊唔寫檔唔寫 DB。設定 → 說明歌詞原理已更新做三步。
  - **播放清單選擇器 + 多選加入 + 行尾「…」選單（同屬 v1.0.8）**：主列表每行行尾次序係心心（一直顯示）、移除 X（一直顯示）、「…」（成行最右邊、X 隔離，滑鼠 hover 上成行先出現，預留位所以出現嗰陣歌名 / 心心 / X 唔移位）。撳「…」開文字堆疊選單（跟 Spotify 參考圖），只得四項：新增至播放清單、從此播放清單移除、從「讚好過的歌曲」移除、新增至佇列。新增至播放清單開返原有 sheet（尋找播放清單搜尋框、＋新播放清單即場建立、已儲存在清單連封面 / 歌數 / 綠剔），撳清單即加 / 移除。從此播放清單移除喺播放清單畫面先用到，全部歌曲畫面停用（灰色，避免誤觸移除出音樂庫；X 喺全部歌曲照舊係移除出音樂庫）；讚好嗰項未讚好嗰陣變「加入『讚好過的歌曲』」。新增至佇列排喺目前歌曲之後下一首播：開隨機直接插入隨機佇列目前位置之後（舊位置剔走唔重複），閂隨機入 `manualQueueIds`，`next()` 先播佢哋先跟返原本次序，接下來清單亦照呢個次序顯示。多選：Ctrl+click 逐首加 / 減、Shift+click 揀範圍（跟顯示次序，連搜尋過濾）、Ctrl+Shift+click 將範圍加加入現有多選；普通單擊揀一首（清走多選）、雙擊播放照舊。揀中行有 `multi-selected` 樣式；喺多選行撳「…」/ 開 sheet，操作成批目標（sheet 綠剔 = 全部已入、半剔 = 部分已入，撳一下補齊 / 成批移除；新建清單一次過加入成批）。效能：多選存 track id Set，Ctrl 只更新嗰一行，Shift / 清除先線性掃一次主列表子元素，唔重建 DOM；sheet 撳清單唔再全量 render 主列表（睇緊嗰個清單先 render，讚好清單只更新目標行心心）。
  - 版本升到 1.0.8（`tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / `package.json` / `src/index.html` 版本字串）。驗證：node --check 通過；背景狀態矩陣 + 還原 + 羅馬拼音邏輯模擬 90 項斷言全過；`background.rs` standalone 編譯 + 單元測試通過（唯一檔名、換圖刪舊檔、magic 認格式、假圖片拒絕）。Windows 實際行為（WebView2 繪圖 / cache、asset 協定讀圖）要 Windows 證明。**唔好推去 GitHub、唔好打 tag**——parent 問用戶確認冇嘢再加先至一次過 upload。
- **v1.0.6 兩步歌詞搜尋 / 主列表專輯欄 / Spotify 式隨機佇列 / UI v1 快照（2026-12-12）：**
  - **兩步歌詞搜尋**：舊版上網搵歌詞淨係歌名 + 歌手一齊向 LRCLIB 搵，cover 歌嘅歌手標籤係翻唱者、LRCLIB 入面首歌掛原作者名，對唔上就搵唔到。修法：第一步照舊歌名 + 歌手；搵唔到先至第二步淨係歌名搵，但結果要過時長把關——同首歌差超過約 5 秒一律唔接受（首歌時長未知就全部唔接受），寧願當搵唔到都唔入同名另一首歌嘅詞。兩步都保留原語言優先評分；LRCLIB 兩步都冇先至用 lyrics.ovh 純文字後備；上網搵返嚟嘅歌詞照舊唔寫檔、唔寫 DB。設定 → 說明嘅歌詞原理已同步更新。
  - **主列表專輯欄**：主歌單每一行中間空位加咗專輯名（`.t-album`），有專輯標籤先顯示文字、冇就留空（唔放 placeholder），欄位闊度照留令各行對齊；次要色、過長省略號、hover 睇全名；窄窗（≤900px）先收窄、再窄（≤760px）隱藏，唔擠壓歌名同右邊掣。搜尋亦改為歌名 + 歌手 + 專輯一齊配對。
  - **Spotify 式隨機佇列**：舊版每次按下一首就獨立隨機揀一首，上一首返唔到啱啱播嗰首、接下來清單同實際播放次序無關。修法：開隨機嗰一刻將目前歌單一次過洗牌生成固定佇列（存 track id），播緊嗰首放第一首唔切走，其餘洗牌排後面；下一首 / 上一首 / 播完只沿佇列行（上一首播咗超過 3 秒先重播目前嗰首，否則退返佇列上一個位置），唔會每首重新洗牌；閂咗再開係主動重新洗牌，開隨機 + 循環關閉播完一輪亦會自動重新洗牌（見下）。閂隨機就丟棄佇列，跟返原本歌單次序由目前歌曲位置繼續。循環跟目前生效次序（開隨機 + 全部循環沿同一份佇列循環、閂隨機沿原本歌單循環，單曲循環照舊）。**開隨機 + 循環關閉係無限隨機**（用戶澄清）：佇列播到尾——自動切歌定手動按下一首都一樣——就自動重新洗牌生成新佇列繼續播，唔會停、唔會繞返去舊佇列頭；新佇列第一首唔會係啱啱播完嗰首（嗰首會插返去近尾、唔同歌手鄰居嘅位置），歌手間隔跨輪交界都成立，最近播過排後照樣生效。閂隨機 + 循環關閉先至播到歌單尾自動停（手動下一首繞返去頭，照舊）。上一首去到佇列頭：開隨機 + 循環關閉就重播目前嗰首（唔保留上一輪歷史，唔跳返去上一輪），其餘情況繞去尾。接下來清單循環關閉嗰陣只顯示到本輪佇列尾（下一輪次序未生成，唔扮「其後」），自動重新洗牌之後即時顯示新佇列實際次序；媒體鍵 / 迷你視窗經同一條 next/prev 路徑。接下來清單顯示嘅就係實際佇列次序；媒體鍵 / 迷你視窗經同一條 next/prev 路徑，次序一致。洗牌會盡量唔連續同一歌手，亦令最近播過嘅歌傾向排後；佇列期間新加入屬於同一清單嘅歌排到佇列尾，被移除嘅歌即時剔走。
  - **UI v1 快照**：今批 UI（連專輯欄）定為 UI 第一版，留咗兩個還原點——本機 git tag `ui-v1`，同埋 project 入面 `ui-versions/index-ui-v1.html`（`src/index.html` 嘅完整副本）+ `ui-versions/README.md` 還原說明。快照檔案唔會俾程式載入，唔影響 build；之後改 UI 改壞咗，可以照 README 將快照複製返去 `src/index.html`，或者用 git tag 還原。
  - **設定 → 介面版本（同屬 v1.0.6）**：設定「外觀」組加咗「介面版本」頁，而家第一版 UI 正式叫 **ui_V1**，係目前唯一選項，顯示為已選中（「目前使用」徽章 + 剔號）。選項由 JS 嘅 `UI_VERSIONS` 登記表生成；選擇經 `saveNativeSetting("player.ui_version", …)` 存入 SQLite，開機 `restoreNativeSettings` 讀返套用（`document.body.dataset.ui = "ui_V1"` + `body.ui-v1` class；`body.ui-v1` 冇任何覆寫規則，所以個樣同而家一模一樣）。之後加新 UI 版本只要喺登記表加一項、再寫 `body.<新 class>` 嘅 CSS 覆寫，設定頁會自動列出，唔使改頁面結構。`ui-versions/index-ui-v1.html` 快照已同步更新做包含呢頁嘅最終版 `src/index.html`。
  - **右邊黑 bar（同屬 v1.0.6）**：成個 UI 最右邊有一條全高黑色直條。根因係 v1.0.4 嘅 `scrollbar-gutter: stable` 當時加喺 `html,body`，v1.0.5 改咗 contained scroller（`html,body{overflow:hidden}`、`.main-col` 自己捲）之後條規則冇跟住移除，root gutter 照樣喺視窗右邊預留約 10px 嘅槽；固定元素（`#bgLayer` / `#titleBar` / `#playerBar`）闊度跟扣除 gutter 後嘅 viewport 計，入唔到條槽，`html` 又冇設 background，條槽就露出 `color-scheme: dark` 嘅黑色畫布。修法：`html,body` 明確 `scrollbar-gutter: auto`，overlay scrollbar 嘅 selector 剔走 `html,body`，只留真正會捲嘅內部容器（`.main-col` / `.sidebar` 等）用 `stable`——唔移位、hover 幼 pill、contained scroller 唔穿透播放器全部照舊，自訂背景圖去到視窗右邊緣。`ui-versions/index-ui-v1.html` 快照已同步做修好黑 bar 嘅最終版。
  - **更新安裝彈「Error opening file for writing」（同屬 v1.0.6）**：程式內更新嗰陣 NSIS 安裝程式寫唔入 `music-player.exe`，彈 Abort / Retry / Ignore。根因：Tauri updater 啟動安裝程式之後先 `exit(0)` 舊程式，安裝程式行得快過舊程式完全結束，exe 仲俾舊程式鎖住。修法雙重保障：(1) 新增 `src-tauri/nsis/hooks.nsh`（`bundle.windows.nsis.installerHooks`），`NSIS_HOOK_PREINSTALL` / `PREUNINSTALL` 喺複製檔案之前先 `taskkill /F /IM music-player.exe` 關閉仲行緊嘅舊程式（包括迷你視窗 / 系統匣同一個 process）並等檔案鎖釋放，手動行 setup.exe 覆蓋安裝一樣唔會彈嗰個框，唔使用工作管理員；(2) 前端更新流程改做發現新版先確認、先 flush 設定 / 播放清單，先至下載安裝，唔再一發現就自動裝。
  - **右邊黑 bar 仲喺度 + 標題列唔 resize 一下拖唔郁（同屬 v1.0.6）**：兩個問題同源——WebView2 啟動嗰陣 webview 大小 / 排版未同視窗 client area 對齊，要用戶自己 resize 一次先正常（黑 bar 係未覆蓋嗰條邊露出黑色畫布；標題列 hit-test 錯位所以拖唔郁）。修法：Rust `setup()` 啟動後自動輕推視窗闊度 +1 再還原，觸發 WM_SIZE 令 WebView2 即刻重新排版（最大化 / 最小化唔推）；`html,body` 底色改做程式背景色、`tauri.conf.json` 主視窗加 `backgroundColor: #120826`，任何未覆蓋嘅邊都係程式色唔係黑；拖動區子元素 `pointer-events:none` + 子元素都加 `data-tauri-drag-region`，令 Tauri 原生拖動 target 永遠係 `.tb-drag` 本身；`setupTitleBar` 重複呼叫嗰陣再同步最大化快取，原生就緒 / 字體載入後強制派 resize 重新排版。
  - **設定 → 效能頁開關（同屬 v1.0.6）**：效能頁原本靠 `performance.js` 用文字搜尋脆弱注入、開獨立彈窗，注入唔到嗰陣成頁唔見、得返解說冇開關。修法：改做正式設定頁（`data-spane="perf"` nav + `#pane-perf`），資源讀數、省電 / 背景模式、後台停用頻譜、後台降低更新頻率、閒置暫停動畫四個開關（`.switch`，連 v1.0.5 嘅簡短解說）、封面縮圖快取 + 清除快取掣齊全；`performance.js` 只負責綁定開關，狀態經 `perf.*` 存入 SQLite + localStorage，重開記得，Rust 還原後會同步返開關顯示。
  - **1010 首撳隨機 lag + 大歌庫效能（同屬 v1.0.6）**：隨機 lag 根因係舊洗牌算法逐首砌佇列嗰陣，每一步重新數歌手、filter、sort，而且 sort 比較入面每次用 `trackById` 線性掃成個歌庫查歌手——O(n² log n) 兼每步 O(n) 次線性查找；Node 模擬 1010 首舊算法約 30 秒/次。修法：歌手一次過建 Map、按歌手分桶、max-heap 逐首揀（O(n log n)，模擬約 0.9ms/次，洗牌質素不變：唔連續同一歌手、最近播過排後）。其他大歌庫熱點一齊修：`syncShuffleQueue` / `viewOrder` / 接下來清單改 Set/Map 查表（舊版 O(n²)）；接下來清單頁未顯示嗰陣唔砌 1010 行 DOM（開頁先砌，撳隨機/循環即刻有反應）；主清單同接下來清單用 DocumentFragment 一次過入 DOM、封面 `loading=lazy`、行 `content-visibility:auto`（畫面外唔即刻載圖/排版，唔做虛擬列表，拖動排序/捲動行為不變）；搜尋打字 debounce 120ms + 搜尋文字逐首快取；撳心形、揀歌只更新嗰一行唔重砌清單；播放清單封面拼圖夠 4 張就停；加入/背景重掃用路徑 Map 去重，背景重掃逐個資料夾唔再重砌清單、全部掃完先 render 一次。轉歌本身已經只更新兩行（`updatePlayingRows`），頻譜 ~30fps + 背景停、設定儲存 debounce，查過冇大問題冇改。
  - **歌詞頁耐冇睇跳返目前句掉幀（同屬 v1.0.6）**：根因三樣夾埋——歌詞頁唔可見嗰陣 `timeupdate` 照樣逐句 paint 全部行（opacity/blur/transform 逐行 assign，觸發 .72s transition 同大字 blur 重繪）+ rAF 捲動；返嚟嗰陣仲要用 880ms 動畫長距離捲去目前句，成版大字連 blur 同 mask 每 frame 重繪。修法：歌詞頁唔可見（全屏閂咗/切咗頁/視窗背景）嗰陣只記低待同步、唔 paint 唔捲；開返歌詞頁/視窗返前景嗰陣一次過 snap 直接定位到目前句（唔長距離動畫、唔閃光暈）；seek 跳好遠一樣直接定位，近距離逐句跟唱平滑捲動照舊。逐句 paint 只更新上一句/今句 ±4 行範圍、值冇變唔 assign（唔觸發無謂 transition）；目前句改二分搜尋；歌詞行用 DocumentFragment 一次過入 DOM。大字、未唱行淡色、光暈、撳行跳時間全部照舊。
  - 版本升到 1.0.6（`tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / `package.json` / `src/index.html` 版本字串）。Linux VM 缺 GTK 開發庫（`gdk-3.0.pc`），`cargo check` 跑唔到，同之前幾批一樣嘅限制。**唔好推去 GitHub、唔好打版本 tag**——parent 另外處理發佈（`ui-v1` tag 由 parent 推，佢唔符合 `v*` 觸發條件，唔會觸發 release workflow）。
- **v1.0.5 自訂背景圖 / Discord / scrollbar / 效能解說 / 拖放提示 / 媒體鍵 / 診斷頁 / 標題列設定掣 / 底部歌名省略號 / 迷你播放器（2026-12-12）：**
  - **自訂背景圖重開唔見咗**：`bgInput` change handler 只做 `URL.createObjectURL(f)`（session-only blob URL，閂程式就死）同埋存 `player.theme_preset = "-1"`，從來冇寫過圖片落磁碟、亦冇存過圖片路徑。修法：新增 `src-tauri/src/background.rs`（`save_background_image` / `clear_background_image`，手寫 base64 解碼、唔加新 crate，20 MB 上限）將圖片複製去 `%APPDATA%\Music Player\backgrounds\custom-bg.<副檔名>`，前端 `bgInput` 經 `saveBackgroundImage()` + `saveNativeSetting("player.bg_image", path)` 存絕對路徑；開機 `restoreNativeSettings` 先讀 `player.bg_image`，圖片唔見咗就清設定、退返去存低嘅 preset；撳 preset / 自訂純色會清 `player.bg_image`。自訂純色背景（`#bgColor`）同自訂主色（`#accentColor`）本身已經經通用 listener 存 `ui.bgColor` / `ui.accentColor`，查過冇同類 bug，只係補返佢哋唔清 `player.bg_image` 嗰個缺口。
  - **Discord Rich Presence 用唔到**：前端只行已廢棄嘅 WebSocket RPC（`ws://127.0.0.1:6463`，Discord 會按 Origin 驗證、Tauri 嘅 `https://asset.localhost` 唔會過），而且 `discord.rs` 收到唔到 READY 都當連接成功、送 `assets: { large_image: "cover" }`（從來冇上載過嘅圖 key，Discord 會成個 presence 掉咗）。修法：`discord.rs` 重寫——Windows 行 named pipe（`\\?\pipe\discord-ipc-{n}`，Win32 原生呼叫、唔加新 crate），connect 一定要收到 READY 先當成功，`set_activity` 唔再送 `assets`，時間戳用秒；前端改行原生 `discord_set_activity_cmd` / `discord_connect_cmd`；設定 → 診斷加 Discord 連接診斷行。**用戶必須做嘅嘢（程式碼修唔到）**：去 discord.com/developers 開一個 Application，將佢嘅 Client ID 填入「設定 → Discord → Client ID」，並且喺 Discord「設定 → 活動隱私」開「將目前活動顯示為狀態訊息」。冇有效 Client ID，Rich Presence 點都唔會 work。
  - **歌單 scrollbar 捲到底穿透到底部播放器**：主歌單係跟 document / body 捲，`#playerBar` 係 `position:fixed` 半透明磨砂，viewport scrollbar 嘅白色 thumb 喺捲到底嗰陣會透出嚟；實測證明 viewport scrollbar 畫喺所有頁面內容之上，連 z-index 9999 嘅 fixed 紅色遮片都蓋唔住佢。修法：改做 contained scroller——`html,body{overflow:hidden}`，`.main-col` 自己 `overflow-y:auto`，佢嘅底緣停喺播放器頂緣，scrollbar 唔再伸落播放器下面；v1.0.4 嘅 overlay scrollbar（固定 10px、`scrollbar-gutter: stable`、唔移位）原封不動，只係將 `.main-col` 加返入嗰啲 selector。
  - **設定 → 效能冇解說**：`performance.js` `buildPane()` 每行得個開關掣。修法：每行加返標題 + 一行簡短解說（省電 / 背景模式、後台停用頻譜、後台降低更新頻率、閒置暫停動畫、封面縮圖快取），只喺效能頁入面，主畫面冇加字；input ID 唔變，listener 照行。
  - **拖放提示 overlay 太大 + 放完唔消失**：`#dropOverlay` 係 `position:fixed;inset:14px`，蓋住成個視窗（包括標題列同頂部功能掣）；消失路徑得返 HTML5 `window drop`（原生模式下 wry 攔截咗，唔會觸發）同 `tauri://drag-leave`（drop 之後唔會派發），`mp-drop-done` / `mp-drop-failed` 嗰幾條路從來冇清過 overlay。修法：overlay 改為每次 `showDrop()` 用 `.panel` 嘅 `getBoundingClientRect()` 計返歌單內容區（+6px inset），唔再蓋頂部；`hideDrop()` 加返喺 `handleDroppedResult` 開頭、`tauri://drag-drop` / `mp-drop-paths` / `mp-drop-failed` / `nativeAddDroppedPaths` catch / `pollAppDiag` 新 drop 分支——成功失敗都會即刻消失。
  - **媒體鍵暫停 / 轉歌彈「無法播放此檔案格式」**：一撳媒體鍵會經三條平行路徑觸發——Rust global shortcut → `media-key` 事件、Windows SMTC → `navigator.mediaSession`、迷你視窗 `mp-command`——`next()` 被叫兩三次，兩個 `loadTrack()` 打架，第二個 `audio.src` 中斷第一個 `play()`，AbortError 之後 `reportPlaybackError` 誤判做格式問題。修法：單一入口 `handleMediaKey(action)`，350ms 內任何重複指令去重；`__mpMediaKey`、mp-command、mediaSession 全部經佢行；`reportPlaybackError` 遇到 AbortError 只寫診斷行、唔彈 toast、唔行 blob 後備。
  - **診斷獨立一頁**：設定加咗「診斷」頁（nav 在說明之後），播放診斷 / 拖放診斷 / 媒體鍵診斷 / 歌詞資料夾 / 設定儲存 / 應用程式更新（檢查更新掣喺呢度，唔重複）/ 封面主色 / Discord 連接 8 行全部搬過去；說明頁留返一般說明 / 快速入門；toast 入面嘅「設定 → 說明 → 播放診斷」改做「設定 → 診斷 → 播放診斷」。
  - **標題列加設定掣**：自訂標題列最小化隔離加咗齒輪掣 `#tbSettings`（`setupTitleBar` 綁 `openSettings()`，拖動區會跳過佢），原本歌單右上角「設定」掣留低。
  - **底部播放器歌名「穿」**：每行本身已有 ellipsis，但 `.bar-meta` / `.bar-info` 冇 `overflow:hidden` 夾住，個別狀態下長標題仍可穿出盒外壓住隔離啲掣。修法：兩層加 `overflow:hidden`、標題行加 `min-width:0`、歌名 / 歌手加原生 `title` 屬性（hover 睇全名）；靜態截斷 + 省略號，唔用跑馬燈。Chromium 實測：1280px 同 720px 長標題都會變「…」，唔會壓到隔離掣。
  - **迷你播放器壞咗**：三個根因——(1) `tauri-bridge.js` `boot()` 唔分視窗，一律 `tb.hidden = false`，結果迷你視窗（64px 高）頂部多咗成條 38px 標題列，遮住大半個迷你橫條；(2) 進度線喺頂部（`.mini-prog-top{top:0}`），唔係底部；(3) 標題列喺迷你視窗顯示亦令 `setupTitleBar` 嘅其他假設失效。修法：橋接按 window label 判斷，迷你視窗保持收起標題列，`setupTitleBar()` 喺迷你模式明確 `tb.hidden = true`；進度線改到底部（`.mini-prog{bottom:0}`）。格式跟用戶要求：左邊封面、歌名（ellipsis）+ 歌手名、愛心、上一首 / 播放 / 下一首、底部幼進度線，**唔加倒拇指掣**（用戶已更正）。高度鎖死不變：`tauri.conf.json` mini 視窗 `minHeight = maxHeight = 64`，`minWidth 300` / `maxWidth 640`，橫向 resize only；hover 展開只改闊度（360→560px，高度永遠 64）。
  - **迷你播放器開嗰陣主視窗要收起**：舊版 `toggle_mini_player_cmd` 只 show / hide 迷你視窗，主視窗繼續開住，兩個一齊喺畫面度。修法：開迷你嗰陣 Rust 同時 hide 主視窗；收起迷你（toggle / 迷你關閉掣 / 迷你視窗 ✕ / 系統匣「迷你」）嗰陣返返主視窗，唔會兩個都唔見。新增 `show_main_window_cmd` 供迷你關閉掣呼叫；「放大」本身已經經 `mp-command` "expand" 返返主視窗。
  - **迷你 hover 掣改放小黑框**：釘選 / 放大 / 關閉三個掣本身已經係 hover 先出現，依家改放喺一個黑色圓角容器入面（`rgba(8,8,10,.92)` + 幼邊框 + 陰影，hover 先顯示，唔 hover 收起），唔再係直接排喺橫條上面。
  - **撳完進度條跳時間，進度條卡死唔郁**：`timeupdate` 更新進度嗰陣用 `document.activeElement !== seek` 判斷「用戶係咪拖緊」——撳完進度條，個掣會一直留喺 focus，之後每次 `timeupdate` 都跳過 `seek.value` / `setFill`，進度條 UI 就永遠停喺撳嗰個位（歌繼續播，時間文字照行）。Chromium 實測重現：撳 60% 位置後 2.5 秒，`currentTime` 由 18.3 秒行到 20.5 秒，`seek.value` 死守 601、`--fill` 死守 60.1%。修法：改用真正嘅拖動旗標 `__seekScrubbing`（pointerdown / keydown 開始，pointerup / keyup / change / blur / pointercancel 結束），放開即刻恢復跟隨；修完再測：撳完 2.5 秒後 `seek.value` 607 → 673，`--fill` 67.3%，同 `currentTime` 同步行。
  - **v1.0.5 Windows release build 失敗修復（E0277，2026-12-12）**：`discord.rs` 嘅 `PipeStream` 包住 raw HANDLE（`*mut c_void`，唔係 `Send`），但 `IpcStream` 要求 `Send`，Windows runner 編譯失敗。修法：`PipeStream` 改存 `std::os::windows::io::OwnedHandle`（本身係 `Send`，drop 時自動 CloseHandle，唔使再自己寫 Drop）；CreateFileW 成功先驗證有效再轉 OwnedHandle，ReadFile / WriteFile / SetNamedPipeHandleState 改用 `as_raw_handle()`。命名管道、READY 握手、唔送 assets、診斷行為全部不變。Linux VM 嘅 `cargo check` 驗唔到呢個錯——`discord.rs` 嘅 pipe 模組係 `#[cfg(windows)]`，Linux toolchain 根本唔會編譯佢，呢部機仲缺 GTK 開發庫（`gdk-3.0.pc`），所以 Windows build 成功只能由 GitHub Windows runner 證明。
  - 版本升到 1.0.5（`tauri.conf.json` / `Cargo.toml` / `package.json` / `src/index.html` 版本字串）。**唔好推去 GitHub、唔好打 tag**——parent 另外處理發佈。
- **v1.0.4 scrollbar / 主題 / 封面主色 / 自動更新（2026-12-12）：**
  - **設定開住會捲到背後**：彈窗只係 toggle hidden，背後主畫面完全冇鎖。修法：計數式背景捲動鎖 `lockBgScroll` / `unlockBgScroll`（設定 / 加入清單 / 歌詞編輯器 / 播放裝置四個彈窗共用，疊住開都唔會提早解鎖），`closeNow()` 還原嗰陣會檢查仲有冇彈窗開緊；全屏頁繼續用自己嗰把 `np-open` 鎖。
  - **scrollbar 一出就推郁文字**：舊版 scrollbar 闊度由 0 → 8px 跳變，傳統 scrollbar 佔版面空間。修法：闊度永遠固定 10px + `scrollbar-gutter: stable` 預留槽位，內容闊度唔再變；thumb 平時透明，hover 先淡入（.25s），移到 thumb 上面再變粗變亮（border-width 收窄，闊度唔變）；軌道永遠透明、無黑邊。外觀跟參考片：幼身白色圓角 pill（可見約 6px），浮喺內容上面。Chrome 實測：設定面板 `.set-row` 闊度 758px，內容未滿 / 塞滿 5000px 之後都一樣，零移位。
  - **主題頁 13 個圓圈全部空心**：喺真 Chromium 入面舊寫法本身 render 得正常（7 個背景主題 + 6 個主色嘅漸變全部有），用戶 Windows 機上面就全部空心，原因喺用戶環境重現唔到。修法：圓圈顏色改由 stylesheet class（`data-t` / `data-a`）直接提供，JS 再以 `style.background` property 賦值一次，唔再只依賴 innerHTML 字串入面嘅 style attribute；選中狀態加粗到 3px。Chrome 實測：13 個圓圈全部顯示正確顏色，撳 森林綠 / 金橙 會即刻生效（`--accent` 變 #fbbf24，選中狀態正確）。
  - **主題 / 主色撳完重開打回原形**：舊版 preset 撳落去即刻生效，但完全冇寫庫。修法：撳 preset 存 `player.theme_preset` / `player.accent_preset` 編號，開機喺 `restoreNativeSettings` 還原（喺 ui.* 迴圈之後先套用，唔會俾舊嘅自訂色蓋過）；自訂色 / 背景圖就存 -1，等開機留返自訂色。另外修埋：揀 preset 嗰陣會清走自訂背景圖，否則 `applyBg` 會繼續用張圖，撳 preset 睇落完全冇反應。
  - **播放頁跟隨封面主色唔 work**：套用嗰邊本身正常（Chrome 實測：set `--accent` 落 `#playerBar`，進度條 / 播放掣 / 音量條即刻變紅），問題喺抽色鏈：(1) `getImageData` 拋錯（畫布被污染）就直接回 null；(2) 失敗都會 cache（`_dynDone = true`、`_dynRgb = null`），之後切返嚟呢首歌都唔會再試。修法：拋錯嗰陣用 `crossOrigin="anonymous"` 再試一次，圖片 6 秒未載入就當失敗，失敗唔 cache（下次切返嚟會再試）；設定 → 說明加咗「封面主色」診斷行，顯示抽到嘅顏色 / 失敗原因，唔再靜默失敗。
  - **自動更新仍然未生效（v1.0.3 release 欠 latest.json）**：`tauri.conf.json` 嘅 `bundle` 未設定 `createUpdaterArtifacts`（Tauri v2 預設 false）。修法：補返 `"createUpdaterArtifacts": true`，release.yml 明確寫咗 `includeUpdaterJson: true`；端點同公開鑰匙已核對正確。v1.0.4 嘅 release 應該要有 `Music.Player_1.0.4_x64-setup.exe` + `latest.json` + `Music.Player_1.0.4_x64-setup.exe.sig`。
  - 版本升到 1.0.4（`tauri.conf.json` / `Cargo.toml` / `package.json` / 診斷行版本字串）。**唔好推去 GitHub、唔好打 tag**——parent 另外處理發佈。
- **v1.0.3 自動更新 ACL 修復（2026-12-12）：「更新檢查失敗：Command plugin:updater|check not allowed by ACL」**——根因係 project 完全冇 `src-tauri/capabilities/` 資料夾，Tauri v2 預設唔允許任何插件指令。新增 `src-tauri/capabilities/default.json`（`core:default` + 前端實際用到的視窗操作 + `updater:default` + `process:default` + `dialog:default`，全部 17 個權限標識已對照 project 嘅 ACL 清單驗證），適用於 main 同 mini-player 視窗。版本升到 1.0.3。
- **v1.0.2 緊急修復（2026-12-12）：「咩都撳唔到、視窗拉唔郁」**——根因唔係 overlay 蓋住，而係主 script 中途死咗：歌詞編輯器嘅 HTML（`#lyricEditor` 等）擺喺主 `<script>` 之後先出現，但 script 喺 4660 行就綁佢哋嘅掣，`$("lyricEdSave")` 係 null，嚴格模式下拋 TypeError，成個 script 即刻停——之後嘅加入 / 設定 / 標題列拖動等綁定全部冇跑到。歌單行因為由 tauri-bridge.js 另外載入所以仲撳到，呢點同用戶條片完全吻合。修法：將歌詞編輯器 HTML 移到主 script 之前；五個綁定加 null 保護；script 尾加 `window.__mpMainScriptOk = true` 標記，以後掣又撳唔到可以即刻知係咪 script 死咗。jsdom 實測：script 零錯誤、標題列顯示返、設定開到閂到、加入掣唔拋錯、全屏頁開到閂到。Rust 程式碼今次冇改過；呢部 Linux VM 而家裝唔到 GTK 開發庫（`gdk-3.0.pc` 搵唔到），`cargo check` / `cargo test` 跑唔到，唔係程式碼問題，上一批嘅 12 項 Rust 測試結果仍然有效。
- `cargo check`（Linux VM）：**通過**（7 個 dead-code 警告），見 BUILD_WINDOWS.md「驗證記錄」。
- `cargo build`（Linux）：**成功**（5 分 31 秒，debug 執行檔 284 MB，僅供驗證編譯，不是 Windows .exe）。
- Windows build：待使用者在 Windows 電腦執行，見 BUILD_WINDOWS.md。
- Windows build：待使用者在 Windows 電腦執行，見 BUILD_WINDOWS.md。
  - **開音效功能就冇聲修復（同屬 v1.0.11）**：用戶更新 1.0.10 後回報開完聲音功能就冇聲。根因：Windows 版歌曲經 asset 協定（http://asset.localhost）播放，同頁面 origin（https://tauri.localhost）跨源；`<audio>` 元素冇 `crossorigin="anonymous"`，媒體唔係 CORS-clean，`createMediaElementSource`（EQ / 音量正常化 / 混響 / 淡入淡出 / 略過靜音 / 頻譜共用 graph）按規格輸出靜音。Tauri asset 協定本身有回 `Access-Control-Allow-Origin`（window origin，查 tauri 2.13 原始碼確認），所以加返屬性（主元素 + 無縫預載元素）媒體就 CORS-clean，graph 有聲。連帶加固：AudioContext 唔係 running（還原設定 / 自動切歌時建立會 suspended）嗰陣，任何用戶手勢、播放、播緊歌嘅 tick（節流 2 秒）都會試 resume；淡入淡出閂住嗰陣播放前主增益還原做 1，唔會俾上一首淡出到 0 拖累；播放裝置 sink 只套用一個目標（graph 存在套 actx，否則套元素），唔再兩邊一齊套用衝突。設定 → 診斷加「音效引擎（Web Audio graph）」行：狀態 / 採樣率 / 輸出裝置 / 媒體 CORS / 主增益 / 各功能開關，仲冇聲就截圖嗰行。驗證：node --check 全過；邏輯模擬 11 項斷言（crossOrigin 存在、sink 單目標、suspended resume）全過；cargo test 21 過。WebView2 實際出聲要 Windows 證明，沙箱測唔到。
  - **開啟檔案位置（同屬 v1.0.11）**：主頁歌曲行「…」選單加第五項「開啟檔案位置」（原本四項保留，呢項加喺最後），撳咗喺 Windows 檔案總管顯示並選中該檔案（`explorer.exe /select,<path>`，Rust `reveal_in_explorer_cmd` 用 Command 參數傳路徑，唔經 shell 拼接，路徑有空格 / 特殊字元都安全；檔案唔存在回錯誤，前端 toast「檔案不存在或無法開啟檔案位置」）。網頁版冇檔案路徑，呢項停用（灰色）。多選嗰陣以撳「…」嗰首為準。Windows 分支以 cfg 替換副本 rustc typecheck 通過；實際彈檔案總管要 Windows 證明。
  - **右鍵選單收窄 + 重新整理按鈕（同屬 v1.0.11）**：全域右鍵（WebView 預設選單）整走，只留兩個位——對住歌曲行（主列表 / 接下來清單）右鍵開同「…」掣一樣嘅五項歌曲選單（貼住游標，右鍵嗰首唔喺多選入面就當單擊揀中佢，喺多選入面就操作成批）；對住側欄播放清單範圍（`#sidePlSec`，包括範圍內空白位）右鍵開「新增播放清單」選單（同 + 掣一樣經 `showNewPlaylistForm(null)` 開新增表格）；對住自訂播放清單右鍵額外有「刪除播放清單」（新增喺先、刪除喺後，同側欄 X 共用 `deletePlaylist`）；「讚好過的歌曲」冇得刪，右鍵只有新增一項；「全部歌曲」唔屬於播放清單範圍，右鍵冇選單。文字輸入框（搜尋 / 改名 / 歌詞編輯）保留原生編輯選單方便貼上；其他任何位置右鍵冇選單。列表右上方排序掣同清空掣中間加「重新整理」掣：重讀資料庫 + 重掃已知資料夾，唔打斷播放；網頁版重繪列表。F5（同 Ctrl+R）照原本咁，唔攔截，行 WebView 預設 reload 成頁。窄窗時 panel-head 本身 flex-wrap，掣會換行唔會擠出畫面。用戶決定跟建議做法做埋 refresh 後封面補查（見下）。
  - **refresh 後補封面（同屬 v1.0.11）**：每次 refresh（「重新整理」掣 / 背景 rescan 完成）之後，淨係檢查冇封面嘅歌所屬 folder 入面一層有冇圖檔可以補（新 Rust 指令 `check_folder_covers_cmd` → `library::list_folder_images`，唔遞迴、唔讀標籤；cover / folder / album / front / artwork 等通用名 × jpg / jpeg / png / webp / gif 都認，舊版 Rust 只認六個固定檔名，cover.webp 會配唔到——今次一併修好，掃描同補查共用 `is_generic_cover_name`）。配對跟返現有 folder-scoped 規則（`folderCoverFor`：嚴格同 folder、專輯名 / 通用名只套唯一專輯 / 同檔名單曲，唔亂套其他專輯嘅圖）；單首加入、唔屬於已知資料夾嘅歌都查到（直接查首歌自己個 folder，唔靠已知資料夾重掃）。有封面嘅歌完全唔郁，唔清封面 cache；前端記住每個 folder 查過嘅圖檔清單簽名（路徑 + 修改時間 `modified_ms`），冇變唔重查配對，負擔保持最低。補到封面即時 render 列表（播緊嗰首同步更新全屏頁）。
  - **解碼 cache 管理（同屬 v1.0.11）**：設定 → 效能加「解碼快取」行，顯示 `%APPDATA%/Music Player/decode-cache/` 目前大細同檔案數（`decode_cache_size_cmd`，只計 .wav 快取檔），加「清除解碼快取」掣（書面語，跟清封面 cache 掣同風格）。清除經 `clear_decode_cache_cmd`：刪晒 .wav 快取，唯獨跳過播緊嗰首正用緊嗰個（前端 `__mpDecodeCacheInUse` 傳入 keep_path），唔影響當前播放；刪唔到嘅都當跳過唔報錯；.wav.part 解碼中暫存唔計唔刪。清完顯示已清除大細 / 檔案數 + 最新統計；前端同時清走指向已刪快取嘅 `_nativeDecodePath` 參照並重置 `_triedNativeDecode`，下次播嗰啲歌重新偵測 + 重新解碼，唔會播去唔存在嘅檔案。原檔永遠唔郁。
  - **歌詞偏移逐首記住 + 在線歌詞快取開關（同屬 v1.0.11）**：歌詞頁 hover 工具嘅同步微調（− / + 0.5 秒，新增「重設」）改為逐首記住——偏移按歌曲路徑存入 SQLite（`tracks.lyrics_offset`，夾 ±10 秒，0 存 NULL），切歌自動載入返嗰首嘅偏移，即時套用到高亮 / 捲動，本地同在線歌詞都跟；舊版偏移係全域變數，切歌就重置。設定 → 歌詞加「快取在線歌詞」開關（預設關閉，維持用戶之前「上網歌詞唔儲存」嘅決定）：開咗之後 LRCLIB / lrc.cx / lyrics.ovh 搵到嘅歌詞經 `set_online_lyrics_cache_cmd` 存入 DB 快取（`lyrics_text` + `lyrics_online=1` 標記），下次即時顯示、斷網都睇到；Rust 保證在線快取絕對唔覆蓋編輯 / 新加 / 匯出嘅快取，本地 .lrc（中央 / 同名檔）照舊優先，重掃讀到同名檔亦可以覆蓋在線快取。同一頁顯示已快取首數同佔用大細（歌詞每首幾 KB，1010 首全快取都只係幾 MB），「清除在線歌詞快取」只清在線嗰啲，編輯過嘅快取同中央 .lrc 唔受影響。關閉開關嗰陣行為同以前一模一樣（在線歌詞淨係留記憶體）；已經快取咗嘅唔會自動刪，要清就撳清除掣。
  - **羅馬拼音歌詞唔用（同屬 v1.0.11）**：用戶要求「有時啲歌就算搵到歌詞如果係羅馬拼音不如唔用（打比如日文歌）」。新把關 `isRomajiLyrics`：歌曲標籤（歌名 / 歌手 / 專輯）含假名、漢字或諺文，而在線歌詞成份（剔走 LRC 時間戳 / 標籤後）冇假名漢字諺文、淨係拉丁字母，就拒絕嗰份——LRCLIB 候選逐個跳過（等日文候選有機會贏）、lrc.cx 拒絕就去 lyrics.ovh、全部都係羅馬拼音就顯示搵唔到；快取開關開咗都唔會存入快取，已存入嘅舊羅馬拼音在線快取讀出嗰陣同樣把關（唔顯示，之後照常上網再搵）。唔誤殺：英文歌標籤全拉丁字母照用英文詞；日文歌詞夾雜英文句子，成份有假名 / 漢字就接受，唔逐句判斷。本地 .lrc 同編輯過嘅歌詞係用戶自己嘅，唔行呢個把關。中文歌同理（全拼音拒絕），韓文歌同理。
  - **純文字歌詞自動捲動 + 速度控制（同屬 v1.0.11）**：用戶同意自動化方案並要求設定加速度控制。設定 → 歌詞加「純文字歌詞自動捲動」開關（預設開啟）同「純文字歌詞捲動速度」slider（0.5×–2.0×，預設 1.0×，顯示倍率，經 `ui.lyricPlainSpeed` / `ui.swPlainLyricScroll` 持久化，即時生效）。只適用冇時間戳嘅純文字歌詞，同步歌詞完全唔受影響。目標位置 = 可捲高度 ×（目前時間 / 時長）× 速度倍率（夾喺 0–底），1.0× 播完啱啱捲到底；rAF 逐 frame 向目標插值平滑捲動，唔係 timeupdate 一格格跳。手動捲（滾輪 / 觸控）即刻暫停自動捲動約 4 秒，唔同用戶爭，停手後由而家位置慢慢追返進度位置；seek（`seeked`）即刻跳去對應位置；暫停播放停低、再播繼續；歌詞頁唔可見唔行 rAF（跟返 frame-drop 修復），返嚟 snap 一次過定位；歌詞遲載入（播到一半先搵到）即刻定位到目前進度。設定 → 說明「歌詞顯示」已同步。驗證：node --check 全過；邏輯模擬 13 項斷言（目標位置計算、手動暫停 / 恢復、插值收斂唔過衝、接線）全過。Windows 實際捲動手感要用戶證明。
  - **純文字歌詞自動捲動圓形掣（同屬 v1.0.11）**：用戶要求 hover 開關加喺歌詞頁右下角（截圖圈住位置，底部播放欄之上）做圓形掣。`.plain-scroll-btn` 絕對定位喺 `.lyric-stage` 右下角（right/bottom 16px，窄窗 10px、42px），跟 lyric-tools 一樣滑鼠移入歌詞區（`#paneLyrics:hover` / focus-within）先浮現；只喺目前歌詞係純文字嗰陣顯示（`updatePlainScrollBtn` 按 `tr.lyrics.type !== "synced"` 加 `.show`，renderLyrics / clearLyricsView 都同步），同步歌詞同冇歌詞嗰陣收起，歌詞頁保持乾淨。圖示係歌詞行 + 向下箭嘴，title / aria-label「純文字歌詞自動捲動」；開啟嗰陣 accent 漸層底（`.on`），關閉灰底淡圖示。撳掣同設定 → 歌詞開關係同一個狀態（`plainLyricScrollOn`，經 `ui.swPlainLyricScroll` 持久化）：圓形掣撳咗即時更新設定開關 aria-checked 並 toast，設定開關撳咗（包括開機還原 click）亦即時更新圓形掣。觸控裝置（hover:none）純文字歌詞嗰陣常駐顯示。驗證：node --check 全過；靜態斷言（圓形 / 右下角定位 / hover 浮現 / 開啟狀態 / 同步接線 / 純文字先顯示）全過。Windows 實際 hover 手感要用戶證明。
- **v1.0.13 全面自我檢測 + 優化 + motion 整靚 + 頂欄圖示細返（2026-12-13）：** 三區排查（JS/Rust/CSS）。JS 修：播放清單自訂封面 blob URL 唔再寫入 DB（重開爛圖）、切歌 bump lyricFetchSeq 防舊歌詞蓋新歌、接下來清單全屏閂咗唔再全量重建、背景重掃 cover 配對 defer 到掃完做一次 + folderCoverFor 按 folder 分桶、trackById 共用 Map 快取（renderPlHead/persist/封面拼圖 O(n²)→O(n)）、ui_V2 還原後 render、頻譜讀 __perfSpectrumAllowed、迷你視窗唔送 Discord、web 加檔 render coalesce 200ms。Rust 修：掃描/拖放/封面檢查/裝置列舉/Discord/清 cache 改 async command 唔阻塞主線程、upsert 用 COALESCE 保住舊 metadata（標籤讀取失敗唔洗走）、掃描後清幽靈歌（檔案已不存在）、中央歌詞核對 owner 標記、MP4 probe 逐 box seek 搵 moov（moov-at-end 大檔都偵測到）、背景圖保留上一張俾 probe 失敗退路、解碼 cache 驗 RIFF + 唯一 tmp 名 + 清 .part 殘檔、媒體鍵只認 Pressed、歌詞快取/偏移 update-only 唔建幽靈列、busy_timeout、Discord 欄位截 128 字 + clear 重置節流、WASAPI 只喺 VT_LPWSTR 先 CoTaskMemFree、read_lyric 限 .lrc/.txt 2MB。Motion：側欄收起 transition cascade 覆寫修復（圖示滑動置中唔再 snap）、動畫速度 --anim-f 變數 + specificity 修正（歌單入場/設定頁/專輯拖動都跟速度）、全屏收起 timer 跟速度、button:active 只縮圖示掣唔再成行縮、設定彈窗入場 + backdrop fade、選取框/文字色 transition、switch 圓點 transform、ui_V2 專輯組 content-visibility:auto（大曲庫捲動）。頂欄圖示按比例縮細約 12%：漢堡 28→25、< > 26→23、重新整理 24→21、齒輪 27→24、logo 32→28、標題 19→17、欄高 46→42。之後用戶再報 logo 太細、收起側欄圖示唔置中：logo 字體 28→36px（36px 格，視覺同標題字相若）；收起置中根因係 .sidebar scrollbar-gutter:stable 右邊預留 10px 槽推偏內容中心，收起改 stable both-edges + padding 左右歸零，量度全部圖示中心同欄中心一致。效能模擬 5000 首：shuffle ~1.6ms、專輯分組 ~1.3ms、id Map 求和 ~0.2ms（V8 實測）；DOM 全量重建仍係大曲庫主要成本（content-visibility 緩解捲動）。驗證：node --check 全過；cargo test 27 過 1 ignored。截圖工具今次出唔到圖（headless Chromium 啟動失敗），Windows 實際顯示/手感未確認。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.16 歌詞編輯器設時間儲存 bug 修（2026-12-13）：** 用戶截圖 EMAPACE / EMA 編輯歌詞，全部時間顯示 00:00.00、[ti:]/[ar:]/[al:] 當歌詞行、一行文字含原始 [00:16.95]，撳 ⏱ 設為播放時間再儲存會有 bug。邏輯模擬重現：來源得 1 行有時間戳、其餘純文字嗰陣 makeLyrics 當 plain，編輯器原樣入行（metadata 同原始時間戳當文字）；儲存 serialize 將已設時間行排前、未設時間行搬檔尾兼 metadata 重複寫入，makeLyrics 讀返變 synced 只剩 2 行，重開編輯器其餘行消失，再儲存永久遺失。修法：新 `parseLyricRows` 保留原次序拆行、metadata 標籤唔入編輯器、行內時間戳抽做該行時間並由文字剝走；makeLyrics 保留 raw 全文，編輯器由 raw 還原全部行；serialize 清走殘留 metadata/時間戳標籤（殘留時間戳抽做行時間防雙重）、header 只寫一次、全部行有時間先排序、有未設時間行保留原次序交錯寫；⏱ 同「在目前時間加入新行」扣返 lyricOffset（同步顯示用 currentTime-offset，唔扣儲存後偏移計兩次）；儲存前同步輸入框內容（手打時間未觸發 change 都唔唔見）。驗證：抽真函數模擬用戶例子（設 30.1 秒儲存、重開）6 項全過；node --check 三檔。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 入錯其他文字系統歌詞拒絕（2026-12-13）：** 用戶截圖消えない温度 - Kotoha（2:53）顯示成份泰米爾文同步詞。Live 查證 LRCLIB 原名 0 候選、日文版登記喺拼音歌名 Kienai Ondo（173 秒），lrc.cx 原名亦返日文版；泰米爾版應係之前入錯快取留低。根因：舊把關只識假名/諺文/漢字/拉丁，泰米爾文 detectScriptLang 回空、評分唔扣、lyricLatinProfile 過濾晒啲行，lyricLanguageMismatch 只查中日韓，快取共用把關所以入錯一次永遠顯示。修法：Unicode 文字系統分類（20+ 家族）+ isWrongScriptLyrics 按標籤容許家族判斷，外來文字行 >=6（或 >=200 字）、佔 >=60%、容許文字 <25% 先拒絕去下一來源，稀疏/混雜照接受；接入 isRomajiLyrics 共用把關（pickBest/applyOnlineLyrics/快取載入）同 lyricLanguageMismatch（lrc.cx/ovh），舊快取錯詞重新搜尋。模擬 10 項全過；node --check 三檔全過。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.16 同名唔同歌手錯詞修（2026-12-13）：** 用戶截圖 Triple Threat - Sān-Z, HOYO-MiX（3:05）顯示 Lady Binladen 嘅英文 rap 詞，要求英文歌就算歌名一樣都要睇其他嘢對唔對到首歌。Live 查證：第一步歌名+歌手（Sān-Z, HOYO-MiX / San-Z / HOYO-MiX）全部 0 候選，LRCLIB 冇登記啱版；淨歌名步返 20 個同名候選，Lady Binladen 版 186 秒同步詞同本曲 185 秒差 1 秒，舊 pickBest 完全唔睇候選歌手/專輯，歌名+時長近就入咗；lrc.cx 後備亦返另一首（最後一句 158 秒），lyrics.ovh 404。修法：候選配對正規化（去變音符號 Sān-Z→sanz、空格標點、feat. 拆歌手），歌手/專輯/歌名逐項評分（歌手啱 +55、明確唔啱 -55，專輯啱 +25，歌名啱 +20）；歌手文字系統唔同（拉丁標籤 vs 假名候選、黒皇帝 vs Kurokotei）當未知唔當唔啱，唔誤殺原文版/翻唱原版。同一步時長接近候選有 >=3 個唔同歌手又冇一個歌手對得上 = 同名歧義，歌手明確唔啱嘅候選直接拒絕；歌手唔啱但未到歧義（翻唱搵原版）先延後行晒條鏈、冇更好先用返；歌手唔啱兼時長差 >5 秒直接拒絕。歧義狀態傳去 lrc.cx：回傳冇 [ti:]/[ar:] 標籤證明係本曲嗰陣覆蓋率要 >=92% 先接受（錯詞 158/185=85% 俾擋）。手動重新搜尋會先清走舊在線快取錯詞畫面。驗證：模擬 14 項全過（Triple Threat 歧義拒絕/啱歌手變體勝出、Galaxy 稀疏、Kien 日文版勝出、英文啱歌手、翻唱原版延後、lrc.cx 歧義覆蓋、名字正規化）+ LRCLIB live 20 候選實測 best=null ambiguous=true；node --check 三檔全過。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.17 安裝程式鎖檔強化 + 安裝完整性檢查（2026-12-13）：** 用戶自動更新嗰陣仍然彈「Error opening file for writing: L:\Music Player\music-player.exe」（程式喺安裝中途俾人重開 / race）。根因核實：tauri-plugin-updater 喺 Windows 一啟動 NSIS 安裝程式就 `std::process::exit(0)`，舊 frontend `downloadAndInstall` resolve 後 confirm + `relaunch()` 嗰段正常行唔到，萬一行到就係喺安裝程式寫緊 exe 嗰陣重開舊程式再鎖檔；舊 NSIS hook 得兩次 taskkill + 固定 sleep，程式未死透、或者用戶見程式閂咗手動重開，都會再鎖。修法三層：(1) `src-tauri/nsis/hooks.nsh` PREINSTALL 改 kill loop（`taskkill /F /T` + `tasklist|findstr` 確認進程真係冇咗，最多約 10 秒），再將舊 exe rename 做 `music-player.exe.old` 先複製新檔——rename 成功即目標路徑暢通，用戶中途撳捷徑都冇 exe 可重開鎖檔；rename 持續失敗（仲鎖緊）就繼續 kill/retry，約 10 秒後彈 Retry/Cancel（`/SD IDCANCEL` 防 silent 安裝 hang），唔再半途失敗留半套安裝；POSTINSTALL 清走 `.old`（`/REBOOTOK` 後備），PREUNINSTALL 同一 kill loop + FileOpen append 可寫探測 retry，POSTUNINSTALL 清 `.old` 殘留。純 core NSIS 指令、label 前綴分開、ASCII only。注意：更新去 1.0.17 嗰次係舊 frontend + 新 installer，靠 hook 嗰層保護；frontend 嗰層（刪 confirm+relaunch、確認框加「安裝期間請勿手動重新開啟」）由 1.0.17 之後嘅更新先生效。(2) 安裝完整性檢查：新 Rust 指令 `install_integrity_cmd` 回版本（`CARGO_PKG_VERSION`）/ exe 路徑 / 大細 / 修改時間 / 缺檔清單 / `.old` 殘留；「設定 → 診斷 → 檢查更新」手動檢查時一併跑，前端 `assessIntegrity` 純函數評估——exe 細過 1MB、Rust 同 UI 版本（新常數 `MP_UI_VERSION`，診斷行同「已是最新」共用）對唔上、缺 `uninstall.exe`（本機開發版軟性措辭可忽略）先警告，`.old` 殘留只提示；有警告先顯示「下載最新安裝程式」掣（Rust `open_latest_release_cmd`，URL 寫死、經 explorer 開預設瀏覽器）。老實講明限制：前端內嵌喺 exe，舊 exe 就係舊介面、updater 會再 offer 更新，所以完整性檢查捉嘅係截斷 / 半套安裝，唔係版本新舊；冇加 sha2（冇官方 hash 可對照，計嚟冇得驗真偽）；WebView2 用 downloadBootstrapper、安裝目錄只有 exe + uninstall.exe，唔查 WebView2Loader.dll 免誤報。更新日誌加 1.0.17（最新 3 版展開，1.0.14 收起）。驗證：node --check 三檔（bridge/performance/抽出 inline script）全過；`assessIntegrity` 模擬 7 項全過（健康/截斷/版本不符/缺檔/淨 .old/null/0 bytes）；`cargo check` 通過（10 個舊警告，冇新增）；NSIS 無 makensis 可編譯，逐行人工審 syntax（IntCmp/StrCmp/IfErrors/MessageBox /SD/相對跳轉）。Windows 未確認（真更新安裝、鎖檔 Retry 彈窗、完整性行同下載掣都要 Windows 驗）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.18 光暈持續時間 + 擴散範圍改名（2026-12-13）：** 用戶澄清 v1.0.16「光暈長度」原意係 lasting 時長，唔係擴散距離；現有擴散控制保留但改名「光暈擴散範圍」（說明寫明擴散半徑，元素 id `lyricGlowLength` 保留兼容已存設定），另加「光暈持續時間」slider（2–30 = 0.2–3.0 秒、步進 0.1 秒、預設 0.9 秒即原本 .9s 動畫），經 `--lyric-glow-dur` CSS 變數驅動 `.glow-pop` 動畫、syncLyrics 移除 class 嘅 timer 同步改用 duration*1000+50，經 `ui.lyricGlowDuration` 持久化；設定預覽每次調整重播淡出動畫、完咗還原靜態光暈。更新日誌加 1.0.18（最新 3 版展開，1.0.15 收起）。驗證：node --check 三檔。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.18 設定拉桿重設掣（2026-12-13）：** 用戶要求全部有得較嘅 bar 前面加 reset 到 default 嘅按鈕（淨 ↺ 圖示、唔使文字），因為拉返 100% 等準確值好難拉得正。實作：`addSliderResets` 喺 EQ band 生成後一次過掃 `.set-slider` / `.slider-row` / `.eq-band` 全部 range slider（設定 12 條：淡入淡出時間 3 秒、速度 100、移調 0、混響 0、音量 85、歌詞字體 32、光暈強度 35、擴散範圍 100、亮度 100、持續時間 0.9 秒、背景暗度 25、背景模糊 0；EQ 10 個頻段各 0），喺每條 slider 前面插入圓形 ↺ 圖示掣（title/aria-label「重設為預設值」書面語）。預設值取 HTML `value` 屬性（`defaultValue`，還原設定改 value 唔影響），EQ band 用 `data-default="0"`。撳掣設返預設值再派 input + change 事件，原本 handler 即時套用（顯示數值、fill、即時效果）+ 通用 `ui.*` 持久化寫庫，唔使逐個接線；速度/EQ handler 用 `e.isTrusted` 判斷用戶親手拉，派發事件唔會誤開播放速度/均衡器開關。底部播放欄音量同進度唔係設定 slider，唔加；動畫速度等 stepper 用 +/- 逐格加減本身拉得正 100%，唔加。更新日誌 1.0.18 加改善項。驗證：node --check 三檔全過；靜態盤點 12 條設定 slider 預設值齊。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.18 切換播放裝置介面修復 + 單剔號（2026-12-13）：** 用戶診斷截圖顯示切換去 SteelSeries Arctis 1 Wireless 失敗「無法建立裝置切換介面（HRESULT 0x80040154）」即 REGDB_E_CLASSNOTREG。根因：`CLSID_POLICY_CONFIG_CLIENT` data4 誤寫（90 83 F5 37 7E 6A 35 55），正確 CPolicyConfigClient 係 {870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}；IID IPolicyConfig {F8679F50-850A-41CF-9C72-430F290290C8} 本身啱，SetDefaultEndpoint vtable 13、CoInitializeEx MTA、CLSCTX_ALL 冇變。另加 Vista 後備成套配對（CPolicyConfigVistaClient {294935CE-F637-4E7C-A41B-AB255460B862} + IPolicyConfigVista {568B9108-44BF-40B4-9006-86AFE5B5A620}，vtable 12），主介面建立失敗先試，錯誤訊息列晒兩套 HRESULT。UI：裝置清單原本 Windows 預設行同目前裝置各一個剔號，用戶要求淨係一個——而家只喺目前系統預設裝置顯示剔號，Windows 預設行 active=false。更新日誌 1.0.18 加修復項。驗證：cargo check / node --check（見下）。Windows 未確認（Linux 編譯唔到 cfg(windows) COM 部分）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **更新日誌照加、入面唔加例子（2026-12-13 用戶澄清）：** 之後每批照寫更新日誌條目，但新條目入面唔好寫「例如…」例子；之前版本條目原封不動，入面有例子都唔理。1.0.18 條目已還原（冇例子），最新 3 版展開係 1.0.18/1.0.17/1.0.16。
- **v1.0.18 歌曲行單擊播放掣（2026-12-13）：** 用戶要求 ui_V1 喺歌單歌曲 icon 加 play logo 撳一下就播、ui_V2 加喺歌曲行附近。實作：主列表每行加獨立 `.row-play-btn` 按鈕（li 內絕對定位，唔嵌套入 `.track-item` 按鈕）；ui_V1 疊喺 42px 封面圖上面（hover/focus 浮現，白色 ▶ + 半透明深色底，窄窗跟 36px 封面），ui_V2 逐首冇封面，▶ 放序號左邊預留位（序號照舊顯示、淨 ▶ 圖示冇圓形底，行 padding-left 32px/窄窗 28px，hover 浮現唔移位）。撳一下即 `loadTrack(i,true)` 播嗰首（清多選、清雙擊計時，唔經單擊選取/雙擊播放計時）；行其他位置照舊單擊選取、雙擊播放，Ctrl/Shift 多選不變。播緊嗰首常駐暫停圖示（右邊 eq 照舊）、撳即暫停，暫停緊 hover 顯示 ▶ 撳即繼續唔重播；狀態經 `syncRowPlayBtn` 喺 `updatePlayingRows` 同步（只查 is-current 同新歌嗰粒，唔掃全清單），相關 `button[data-tidx]` selector 收窄做 `button.track-item[data-tidx]` 免新掣誤中 active/selected。拖動排序 pointerdown 排除 `.row-play-btn`；觸控（hover:none）半透明常駐。更新日誌 1.0.18 加改善項（冇例子）。驗證：node --check 三檔。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.18 診斷頁檢查更新次序（2026-12-13）：** 用戶要求「檢查更新」放喺播放診斷上面一行、診斷簡介下面。`ensureDiagLine` 改為先 append 應用程式更新行（連安裝完整性行、`btnCheckUpdate`、`btnDownloadLatest`），跟住先係播放診斷等其餘診斷行；靜態 pane 本身係診斷標題 + 簡介，所以次序係簡介 → 檢查更新 → 播放診斷。完整性檢查跟住檢查更新一齊搬，行為不變。更新日誌 1.0.18 加改善項（冇例子）。驗證：node --check 三檔。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.18 手動搜尋硬清在線歌詞快取（2026-12-13）：** 用戶確認每撳一次「在線搜尋歌詞」就硬清嗰首歌嘅在線歌詞快取再重新搜尋，錯詞唔再播返。實作：Rust 新增 `clear_online_lyrics_cache_for_song`（只清 `lyrics_online=1` 嗰列嘅 `lyrics_text`，編輯快取、中央/本地 .lrc、逐首偏移 `lyrics_offset` 唔掂）+ Tauri 指令 + bridge `clearOnlineLyricsCacheForSong`；前端 `fetchOnlineLyrics(true)` 先作廢進行中搜尋、清走畫面在線詞同記憶體快取，等 DB 清除完成先以 `cacheCleared` 旗標重新入搜尋（免清除遲到清走新寫入快取；清除期間切歌就唔喺新歌開搜尋；清除失敗照搜尋）。自動搜尋唔行清除、照用快取。更新日誌 1.0.18 加改善項（冇例子）。驗證：node --check、cargo check（見下）。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 播放清單逐個分開加歌（2026-12-14）：** 用戶要求播放清單逐個分開計、唔影響全部歌曲，反正點加都唔會重複。實作：自訂播放清單頁標題加「加入歌曲」掣（讚好的歌曲唔顯示）；喺自訂播放清單頁用上方「加入歌曲 / 加入整個資料夾」或者拖放檔案/資料夾入嚟，歌照入音樂庫一次（原生路徑去重），同時記入嗰個清單 trackIds 並 persistPlaylists 寫庫；每個清單分開計數，全部歌曲淨係音樂庫多咗歌本身、次序唔變。已喺音樂庫/清單嘅歌再加唔重複，toast「已加入 X 首歌曲（新增 Y 首）」。網頁 fallback handleFiles 同步：同名+大細+修改時間去重、目標清單一併加入。空清單提示改做點擊加入歌曲或拖放到此處。更新日誌加 1.0.19（最新 3 版展開 1.0.19/1.0.18/1.0.17，1.0.16 收起，冇例子）。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 拖動邊緣自動捲動 + 閃畫面修復（2026-12-14）：** 用戶影片顯示拖歌去清單頂停住唔識keep住向上捲、同每次拖完閃一次畫面。根因：(1) 拖動只有 pointermove 先更新，冇邊緣自動捲動；(2) 放手後 `renderPlaylist()` 成個清單 innerHTML 清空重建，封面重新解碼 + content-visibility 重新量度，閃一下。修法（ui_V1 單曲、ui_V2 單曲同專輯成組共用）：拖動期間 rAF 迴圈偵測指標停喺 `.main-col` 頂/底 80px 邊緣區，按距離二次方比例持續捲動（貼邊約 950px/s、超出邊緣更快、上限約 2432px/s），捲動量加返入拖動位移（`dragEffectiveDy`）令被拖行跟住指標、落點正確；放手後唔重建清單，數據次序照舊持久化，DOM 節點原地搬去新位置，清 transform 前先關 transition 免彈返，再按歌曲 id 更新各行 `data-tidx`、專輯組 `_albumIdxs`、組內序號同 `lastShownOrder`；行 handler（點擊/心/選單/移除/播放掣/拖動/專輯標題全選）改為即時讀 `data-tidx`/`_albumIdxs`，唔用砌行時捕捉嘅舊索引。冇郁到嘅拖動（取消/原位放手）同樣原地清樣式，唔再 render。更新日誌 1.0.19 加修復項（冇例子）。驗證：node --check 三檔、落點搬位同邊緣速度邏輯模擬。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 頂欄右邊再縮小（2026-12-14）：** 用戶睇完頂欄預覽話都仲係有啲大，今次淨係改右邊再細啲。左邊漢堡/logo/標題同欄高 36px 唔郁；右邊 < > 圖示 20→17、重新整理 19→16、齒輪 21→18、右邊掣闊 47/44→38、最小化/最大化/關閉圖示 16→13（兩個介面共用頂欄）。更新日誌 1.0.19 加改善項（冇例子）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 切換播放裝置收喺聲音設定（2026-12-14）：** 用戶話裝置切換收喺聲音設定算。實作：裝置清單（`#deviceList`，三項式、單剔號、原生 IPolicyConfig 切換邏輯原封不動共用）由底欄彈窗搬入「設定 → 聲音」音量正常化下面「播放裝置」小節；底欄裝置掣同彈窗 HTML/CSS/開關 wiring 全部移除。入聲音頁（showPane）/ 開設定停喺聲音頁（openSettings）經 `window.__mpRenderDeviceList` 重新列舉，devicechange 時設定開住兼停喺聲音頁亦重新列舉。更新日誌 1.0.19 加改善項（冇例子）。驗證：node --check 三檔。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 自動掃描已加入資料夾開關（2026-12-14）：** 用戶想好似 foobar2000 咁有加/拉入去先有動作，預設可以關。實作：「設定 → 播放」最頂加「音樂庫」小節同「自動掃描已加入資料夾」開關（`swAutoScanFolders`，預設關閉，經 `ui.swAutoScanFolders` 持久化）。關閉時 `loadNativeLibraryIntoTracks` 唔再 `listFolders` + 逐個 `scanFolder` 已知資料夾——啟動、重新整理、Rust 檔案監看 `library-changed` 觸發嘅 refresh 全部唔自動加入新歌；音樂庫照舊由 SQLite 還原、已移除歌曲唔復活、補封面（recheckMissingCovers）同 stale bitrate 修正照行。顯式加入（加入歌曲/加入整個資料夾 explicit scan、拖放）不受影響。設定未還原完就載入音樂庫嗰陣直接讀 DB 開關值，避免開咗嘅用戶啟動漏掃；開關由關轉開即刻 refresh 掃一次。說明頁重新整理描述同步更新。更新日誌 1.0.19 加改善項（冇例子）。驗證：node --check 三檔、cargo check。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.19 落點橫線 + motion（2026-12-14）：** 用戶想好似參考圖咁有條橫線知放到邊個位，加埋 motion。實作：檔案拖放同清單內拖動排序（ui_V1 單曲、ui_V2 單曲同專輯成組）共用 `#dropInsertLine`——4px 主色線加白色芯、發光、兩端圓點；位置經 transform 過渡（跟 `--anim-f`，`html.no-anim` 關閉），第一次出現 snap 到位唔由角落滑入，之後轉落點平滑滑動、淡入淡出；清單內拖動原位落點橫線淡啲、其他行照舊 FLIP 讓開；檔案拖放錨點行輕輕讓開 ±4px，落點計算扣返讓開量免中線附近震盪。更新日誌 1.0.19 改善項補一句（冇例子）。驗證：node --check 三檔。Windows 未確認。ui_V1 快照凍結（md5 `4f495604…`），index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.20 繁體歌名簡轉繁顯示（2026-12-14）：** 用戶決定歌名係繁體就直接將歌詞轉繁體顯示，簡體歌名唔理，唔使先搵繁體版再退簡體。實作喺 `renderLyrics` 顯示層（同步+純文字、兩個介面共用）：歌名繁體專用字多過/等於簡體先轉，歌名中性先睇歌手，簡體歌名唔轉；歌名/歌手/歌詞有假名或諺文唔轉。本地內嵌 OpenCC STCharacters 字符表（Apache-2.0，2709 對 BMP，香港寫法覆寫为→為、里→裡等）+ 自編常用詞彙表約 1180 詞消歧（頭髮/發展、乾杯/幹活、皇后/後面、麵條/表面、分鐘/鍾情、複習/恢復、颱風/舞台、日曆/歷史、裡面/公里、一隻/只有），最長詞優先、其餘逐字轉，唔靠外邊服務。只改顯示，快取/本地 .lrc/編輯器/匯出保留原文，搜尋鏈唔受影響。說明頁「歌詞顯示」同步一句；更新日誌加 1.0.20（最新 3 版展開 1.0.20/1.0.19/1.0.18，1.0.17 收起，冇例子）；LYRICS_VERSIONS.md 加 v1.0.20 紀錄。驗證：node --check 三檔全過；內嵌函數模擬 16 項全過。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.20 拖起摺疊 + 多選成疊拖（2026-12-14）：** 用戶影片要求拉歌動畫做好啲——成個拉起就摺疊、放低先還原；ui_V1 唔加落點橫線好睇啲；多選咗嘅歌一次過摺疊疊起、放低先還原。澄清摺疊係疊起嚟嘅樣：頂嗰張實心、下面幾張虛線邊露出少少，唔使加顏色、唔加額外顏色效果，摺疊要落 motion smooth 啲。實作：拖動啟動嗰陣鎖住原位槽位高度（落點計算同其他行讓開距離不變），單曲行摺做緊湊卡（封面縮細、歌手/專輯/格式/時長同行尾掣淡出、輕微縮放，全部 transition 跟 `--anim-f`）；ui_V2 專輯成組拖封面同逐首歌淡出收起、淨留標題卡；多選（撳住嗰首喺多選入面）其他揀中嘅歌淡出摺入疊入面，頂卡下面露出兩層中性色虛線邊卡（逐層收窄向下露出）加中性首數徽章，放低先還原內容再 settle 入槽位，成批經 `reorderAlbumGroup`（已修音樂庫分支跟揀選次序）搬去落點、DOM 原地搬位唔重建；跨專輯/搜尋過濾走嘅揀中歌照成批搬數據、放低後重繪對返分組。ui_V1 清單內拖動排序唔再顯示落點橫線（淨靠空位示意），ui_V2 照舊有線，檔案拖放落點線不受影響。更新日誌 1.0.20 加改善項（冇例子）。驗證：node --check 三檔全過；成批落點/讓開數學模擬 7 項（單首、非連續多選、連續多選、頭尾）無重疊。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.20 ui_V2 專輯拖動再調整（2026-12-14）：** 用戶澄清 v2 專輯嗰個摺疊係畀個 motion 之後淨係拉住標題嗰舊就得，放低就一次過放返曬出嚟，還原都係有 motion。實作：專輯拖動唔再加虛線疊邊同首數徽章（標題本身已有首數，疊邊淨留多選單曲）；`collapseAlbumDrag` 量度 album-body 實際高度再過渡收到 0（唔係淨淡出留空位），標題卡跟指標行；`albumDragApply` 落點槽位只佔標題高度，其他專輯滑埋嚟收窄空位、唔留成張專輯咁大嘅窿，落點以拎走被拖專輯後嘅基準中心判定；放低 `restoreAlbumDrag` 將 body 高度一次過展開，同時其他專輯由摺疊佈局滑去展開後佈局、標題 settle 入槽位，settle 時間跟動畫速度（`animSpeedPct`，關動畫即時），展開完先提交次序原地搬節點，清樣式唔跳。更新日誌 1.0.20 措辭同步（冇例子）。驗證：node --check 三檔；摺疊/展開佈局數學模擬。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.20 播放清單封面拼圖修復（2026-12-14）：** 拼圖邏輯本來已有，但內嵌封面縮圖檔名係「歌曲路徑雜湊-封面內容雜湊」，同一專輯封面逐首 URL 唔同，舊版淨用 URL 去重，清單頭幾首同一專輯就砌出四格一模一樣嘅圖、後面唔同專輯入唔到拼圖，睇落同單張冇分別。修法：`coverDedupeKey` 用內容雜湊認同一張圖（網頁版 blob 用歌手+專輯、資料夾封面 URL 不分大小寫），掃到首四張真唔同先停；三張唔同改左大右二版式唔再重複填位；自訂封面優先不變。`playlistCoverInfo` 回傳簽名，側欄／清單頁大封面簽名一樣唔換 DOM 免閃，拖動排序原地搬行嗰啲唔經全量 render 嘅路徑經 `refreshPlaylistCoverEls` 就地更新拼圖同側欄數目。更新日誌 1.0.20 加改善項（冇例子）。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.20 停用瀏覽器原生尋找（2026-12-14）：** 用戶要求整走 Ctrl+F 網頁尋找功能。主 script Keyboard 段加 capture 階段 keydown 攔截：Ctrl/Cmd+F 同 F3 一律 `preventDefault` + `stopPropagation`，唔彈 WebView2 尋找框，文字欄入面撳都一樣；其他輸入按鍵唔受影響，搜尋用播放器自己搜尋欄。更新日誌 1.0.20 加改善項（冇例子）。Windows 未確認（WebView2 加速鍵係咪俾 JS 攔截完全擋住要實測）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.21 SMTC 媒體鍵（2026-12-14）：** 用戶發現一開播放器媒體鍵就好似鎖死淨係佢用得——舊版 tauri-plugin-global-shortcut 全域註冊搶鍵。改用 Windows SMTC 系統分派（平時啲播放器做法）：新增 `src-tauri/src/smtc.rs`，經 windows crate（0.62，cfg(windows) 依賴）`ISystemMediaTransportControlsInterop::GetForWindow(main hwnd)` 攞 SMTC，啟用 play/pause/next/previous/stop，ButtonPressed 事件經既有 `media-key` 事件返前端 `handleMediaKey`（去重照舊），PlaybackPositionChangeRequested 經 `smtc-seek` 事件 seek。前端 `syncSmtc` 經新指令 `update_smtc_cmd` 同步 title/artist/album/cover_path（pinned/內嵌縮圖路徑，資料夾封面由 asset URL 解返路徑，Rust 轉 file URI percent-encode 做 Thumbnail）/playing/has_track/position/duration（timeline start/end/min/max seek/position）；切歌、play/pause、loadedmetadata、seek 強制同步，timeupdate 最多每秒一次；冇歌停用工作階段唔霸鍵。移除 global-shortcut plugin 同 Cargo 依賴；前端 navigator.mediaSession handler/metadata 停用，免 WebView2 另外開 Chromium 工作階段同原生 SMTC 重複。診斷改顯示 smtc_status + 最後系統按鈕。更新日誌加 1.0.21（最新 3 版展開 1.0.21/1.0.20/1.0.19，1.0.18 收起，冇例子）。Windows 未確認（媒體鍵分派、鎖屏顯示、工作階段有冇重複都要實測）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.21 更新完成通知（2026-12-14）：** 用戶要求下個版本加返平時底部彈通知，更新完成之後彈。實作：啟動還原設定完成後 `checkUpdatedToast` 將 SQLite 存低嘅 `player.last_version` 同 `MP_UI_VERSION` 對照（`compareMpVersion` 逐段比），舊版本細過目前即係更新安裝完重開，延遲 900ms 喺底部用既有 toast 彈「已更新至 vX.X.X」（書面語，停留 6 秒自動消失，`toast(msg, ms)` 加可選時長參數）。呢個功能推出之前嘅版本未存過 last_version：有其他設定即係舊用戶更新上嚟、一樣彈，完全冇設定（首次安裝）唔彈；降級唔彈；無論彈唔彈都寫返目前版本，下次開唔重複彈。手動檢查更新下載完成嗰陣亦彈「更新已下載，正在安裝…」。更新日誌 1.0.21 加改善項（冇例子）。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.21 拖動摺疊 motion 優化（2026-12-14）：** 用戶睇完摺疊範例動畫後要求整完再優化 motion。根因：舊版 pointermove 每個事件即刻 apply（事件率可以高過畫面更新率）、逐幀掃成個清單寫 transform、落點線每幀讀 `getBoundingClientRect` 強制 reflow；摺疊過渡 `min-height/padding/width/height/max-height` 等 layout 屬性，ui_V2 專輯 body 過渡 height 更加係成組逐幀排版（右邊 lag 主因）。修法（ui_V1/ui_V2 共用）：pointermove 同邊緣自動捲動合併入 rAF，一幀最多 apply 一次（邊緣捲動同幀直接 apply、放手前 flush 最後位置）；行中心、槽位前綴和、scroller/落點線座標啟動時一次過量度快取，apply 零 layout 讀取；落點二分搜尋，淨寫 shift 有變嗰幾行；摺疊淨用 transform/opacity——版面一次過 snap 去緊湊卡，高度差 FLIP scaleY、封面 scaleX、歌名 translateX 補滑動，專輯 body 轉 absolute 用 scaleY+opacity 摺入標題；複製疊層 fragment 一次過砌、rAF 先過渡（generation guard 防快速放手誤觸），`will-change` 淨畀被拖行/疊層/專輯 body，clearDragStyles 淨清真係 shift 過嘅行、雙 rAF 還原 transition 唔強制 reflow；drag-shift/settle 同 settle timeout 跟返動畫速度設定。更新日誌 1.0.21 加改善項（冇例子）；BUILD_WINDOWS 驗收項 90。驗證：node --check 三檔全過；落點/shift/槽位數學同舊公式等價模擬（隨機行/專輯佈局 6000 組）全過；拖動 CSS 無 layout 屬性過渡。Windows 未確認（真機 60fps 手感要實測）。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.21 分類掣 + 轉序返頂（2026-12-14）：** 用戶要求搜尋欄下三個掣（歌名掣改走，剩全部/歌手/專輯）撳落去直接做分類唔使搜尋，全部保留；同埋順序每次撳完返最頂唔跟住首歌。實作：`classifyMode` + `classifiedOrder(order)` 喺 `viewOrder()` 排序（跟排序設定）之後再分組——歌手同歌手 group 埋順住排、專輯按專輯（同名唔同資料夾/歌手唔合併）group 且同一歌手專輯相連、分唔到類放最底，組次序跟排序後首次出現、組內照舊，播放次序（`baseOrderIds` 後備路徑）同步。ui_V1 平排顯示分組次序；ui_V2 歌手分類當一張「歌手專輯」分組（標題+大封面+逐首歌）、專輯分類唔同專輯分開，兩者分唔到類逐首分開排最底，標題全選/Shift 範圍照舊。搜尋欄照用（全部搜三欄、歌手/專輯分類搜嗰欄）。分類或非自訂順序唔俾拖動改次序。`__forceScrollTop`：撳分類掣、揀排序（包括撳返同一順序）都強制返頂，renderKey 加 sortMode，錨點還原唔再跟歌。更新日誌 1.0.21 加改善項（冇例子）；BUILD_WINDOWS 驗收項 91。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.22 音量混音身份再修 + 迷你掣狀態同步（2026-12-14）：** 用戶截圖音量混音程式仍然顯示 WebView2（藍色通用圖示）。根因推論：v1.0.19 為免圖示變嚟變去改成每個工作階段只設一次身份，但 Chromium 開新音訊串流（切歌／暫停再播／切裝置）會將同一階段（instance id 不變）嘅顯示名／圖示／分組覆寫返做 WebView2，只設一次就永遠修唔返。修法：`audio_devices.rs` 身份執行緒改每秒核對修復——讀返 GetDisplayName／GetIconPath／GetGroupingParam，同目標（Music Player／exe 圖示／固定分組 GUID）唔同先 Set，冇被覆寫零寫入（混音程式唔刷新），被覆寫即刻修返；程序表連 exe 名一齊讀，診斷行「設定 → 診斷 → 音量混音診斷」經 `get_app_diag_cmd` 顯示自家階段數／程序／目前顯示名／HRESULT／累計修復次數，仲唔啱截圖嗰行就知邊環。另加 AUMID：main 一開始（建視窗／WebView2 之前）`SetCurrentProcessExplicitAppUserModelID("com.musicplayer.app")` 同 tauri identifier 一致，Win11 混音程式／工作列以 AUMID 認身份。迷你掣：之前喺迷你視窗撳關閉／展開返主視窗、系統匣開迷你，主視窗 miniOn 冇收到通知，底部迷你掣開完熄返仲著燈、設定開關亦唔同步。修法：Rust 每次改迷你可見度（toggle／show_main／系統匣／迷你視窗 CloseRequested）emit `mp-mini-visibility`，前端 `setMiniOn` 單一入口同步 miniOn＋掣 active＋設定開關，expand／mini-closed 指令亦經佢，toggle 失敗回復原狀態。版本升 1.0.22，更新日誌加修復項（最新 3 版展開 1.0.22/1.0.21/1.0.20，1.0.19 收起，冇例子）；BUILD_WINDOWS 驗收項 92。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.22 封面播放掣錨定（2026-12-14）：** 用戶截圖 hover 播放掣同封面有少少轉左位，要求跟返圖片郁、下次改 UI 唔好再有 bug。根因：播放掣之前用固定 `left:10px` 相對成行 li 絕對定位，行 padding／邊框一改就同封面走位。修法：封面入 `.t-thumb-wrap`（position:relative、in-flow，喺 track-item 按鈕外面唔嵌套按鈕），播放掣 `position:absolute;inset:0` 填滿 wrapper 置中，封面去邊掣跟到邊；track-item 負 margin + padding-left 預留封面位，版面數值同之前一致（ui_V1 封面 x=10 闊 42、歌名 x=63；ui_V2 ▶ 槽 x=6 闊 20、序號 x=32；窄窗 ≤700／≤640 同步）。撳封面經 wrapper click 轉返行嘅單擊選取／雙擊播放，播放掣自己 stopPropagation。拖動摺疊 wrapper 縮去 28px（FLIP 查詢改 li 範圍），多選疊層複製行連 wrapper 一齊砌（播放掣剔走），下層照有封面。更新日誌 1.0.22 加修復項（冇例子）；BUILD_WINDOWS 驗收項 93。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。

- **v1.0.22 效能優化 1/3/4（2026-12-14）：** 用戶揀淨改 1、3、4，2（資料庫寫入放大）同 5（啟動載入全庫歌詞）唔改。1 閒置計時器：診斷輪詢（3 秒 invoke）淨喺「設定 → 診斷」頁可見先行（refreshIdleTimers 按 pane active/searching 開停，openSettings/closeSettings/showPane/設定搜尋都觸發）；Discord 預覽（1 秒 DOM）淨喺 Discord 頁可見先行，updateDiscordPreview 本身亦加閘；資源讀數去重——Rust 背景執行緒唔再每 5 秒 refresh + emit resource-usage，performance.js 淨喺效能頁可見（MutationObserver 睇 modal hidden / pane class）先每秒 invoke get_resource_usage_cmd，perf.rs 淨刷新本進程（唔再 refresh_cpu_all + 全系統記憶體）。取捨：診斷輪詢本身嘅拖放後備路（mp-drop-done 監聽失敗嗰陣靠輪詢補 toast/重讀）而家淨喺診斷頁開住先有，主路徑 Rust 事件唔受影響。3 封面快取：write_embedded_cover 改內容雜湊去重，同專輯同一封面只存一份原圖 `c<hash>-orig.<ext>` + 一份 512 縮圖 `c<hash>-t512o<原ext>.jpg`（image crate 淨開 jpeg/png/gif/webp/bmp，thumbnail + JPEG；本身 ≤512 / 解唔到 / 尺寸 >8000 或 >40MP 就退返原圖路徑，唔灰格）；cover_path 指縮圖俾清單/專輯組/底部/迷你/SMTC 用，全屏 coverImg/lyrCoverImg/qCoverImg/npBg 經 fullCoverUrl 推返原圖，質素不變，原圖俾清理刪走嗰陣 error 處理退返縮圖。透明圖縮圖轉 JPEG 冇透明底（變黑底），全屏原圖照舊透明。repair_covers 見舊格式封面（逐首原圖）就重新抽取遷移，抽唔到保留舊封面；repair 結尾 prune_cover_cache 真執行 200MB 上限：先刪無引用（舊格式剩低/已刪歌），再刪有引用原圖（全屏退縮圖），最後先刪有引用縮圖（重新整理會重抽）；重用快取檔 mtime 超過一日先 touch，唔會俾當最舊。問題/取捨：(a) 第一次重新整理要逐首重新抽封面遷移，嗰次慢啲，之後快返；(b) 原圖仍然存一份（全屏質素），慳嘅係逐首重複嗰啲，唔係完全唔存；(c) 資料夾封面 cover.jpg 唔入快取，照舊即讀原圖；(d) 釘選封面唔縮圖。4 解碼快取：512MB 上限，decode 新檔後 + 快取命中嗰陣 prune 最舊，keep 播緊嗰首；命中 touch mtime（超一日先寫）；效能頁讀數寫明上限。已超上限嘅舊快取要等下次播解碼歌先清（唔喺 stats 度清，避免刪走播緊嗰首）。更新日誌 1.0.22 加改善三項（冇例子）；BUILD_WINDOWS 驗收項 94。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.22 ui_V2 歌手分類組封面拼圖（2026-12-14）：** 用戶截圖 ui_V2「歌手」分類組（融合同一歌手其他專輯嘅歌）左邊大封面淨係一張專輯封面，要求跟返播放清單封面拼圖設定。實作：抽共用 `distinctCovers`（頭 4 張真唔同封面，`coverDedupeKey` 內容去重，同專輯封面唔重複佔格）+ `collageHTML`（2 並排、3 左大右二、4 張 2x2，版式同播放清單一致），`playlistCoverInfo` 改用同一套（自訂封面優先、讚好心心、簽名唔變）；歌手分類組封面多過一張唔同就砌拼圖入 `.album-cover-collage` 容器（尺寸跟 `.album-cover` 200/138/93px、圓角陰影照舊、圖片 lazy），得一張全幅、冇封面 fallback 照舊；專輯分類同「全部」專輯組照舊單張。更新日誌 1.0.22 加改善項（冇例子）；BUILD_WINDOWS 驗收項 95。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm 先一次過處理，交貨附 zip 留底。
- **v1.0.22 拖動摺疊再修 + Shift 範圍（2026-12-14）：** 用戶截圖單張專輯拖動出現重疊標題、多選摺疊成一舊、v1 摺疊樣衰，要求 fix 埋 v2 同 Shift 第一撳到第三中間全選。根因：單首縮做 38px 藥丸藏歌手/專輯，多選複製行文字擠入縮細高度重疊，單專輯都疊複製標題層；Shift 錨點俾空白取消選取清走（撳封面 wrapper 唔喺 guard 入面，click 冒泡到 panel 清走錨點）。修法（ui_V1/ui_V2 共用）：單首保持原本行完整外觀淨浮起；多選下層淨半透明空卡邊逐層收窄錯開 9px、冇文字；單專輯淨標題卡一張唔疊複製層；panel 空白 guard 加 li[data-tidx]/.t-thumb-wrap，封面 click stopPropagation，Shift 錨點唔再俾清走（撳第一、Shift 撳第三、中間全選，專輯同單歌、上下方向一樣）。更新日誌 1.0.22 加修復兩項（冇例子）；BUILD_WINDOWS 驗收項 96。驗證：node --check 三檔、Shift 範圍模擬。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.22 ui_V2 多專輯拖動（2026-12-14）：** 用戶要求 v2 select 完 3 個專輯可以一齊轉位，嗰陣要畀摺疊疊起效果，要睇範例先。實作：albumDrag 啟動嗰陣認「成張專輯全部歌都喺多選」嘅組，撳住其中一張標題拖就成批一齊搬（自訂順序 + 全部模式先得，照舊）；其他專輯摺入疊（drag-folded-away 由下至上飛向頂卡淡出），頂卡下面疊半透明標題卡（最多露 3 層、逐層向下錯開 26px 露到標題、收窄 8px、徽章顯示專輯數），落點幾何按成批移除高度計（remaining 中心/前綴和快取，rAF apply 零 layout 讀取照舊）。放低成批節點搬去落點即刻展開，FLIP 由疊起視覺位滑去展開後位置，剩低專輯由放低前視覺位滑去最終佈局；取消/原位各自展開返原位唔 regroup；揀中唔成張專輯嘅歌成批搬數據後重繪。單張專輯照舊淨標題卡。範例 GIF：~/workspace/music-player-multi-album-drag-preview.gif（範例繪製，唔係真 app render）。更新日誌 1.0.22 加改善項（冇例子）；BUILD_WINDOWS 驗收項 97。驗證：node --check 三檔、次序邏輯模擬。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
- **v1.0.22 拉檔落點 + 拖放邊界再修（2026-12-14）：** 用戶影片/截圖拉檔入音樂庫去返最底、ui_V2 插入線對唔到位、虛線框邊界上下衝出畫面。根因三個：(1) 放手嗰刻 `updateDropInsert` 計好落點之後即刻 `hideDrop()`，而 hideDrop 入面 `clearDropInsert()` 將落點清走，`handleDroppedResult` 又係先 hideDrop 先 consume，consume 永遠 null，新歌一律排最底（插入線畫得啱、放手唔跟）；修法落點定案 `commitDropInsert()`（tauri drag-drop / mp-drop-paths / mp-drop-done / HTML drop 放手時定案），hideDrop / dragleave / dragend 唔清已定案落點，consume 用完先清，失敗路徑先主動清，定案落點過期由 60 秒延到 10 分鐘（大資料夾掃描）。(2) ui_V2 舊版錨點係指標下面嗰首歌，插入線畫喺專輯入面、闊度跟右邊歌曲欄；修法 ui_V2 一律貼專輯組邊界（組上半=成組之前錨第一首、下半=之後錨最後一首，線橫跨成組闊度畫喺組間空隙，成組輕輕讓開），指標喺組間空隙搵最近組貼邊，冇專輯/歌手標籤嘅合併組照舊逐首；ui_V1 行間空隙一樣搵最近行。(3) `.panel` 係成個清單咁高（rect 高幾萬 px、top 捲到負數），showDrop 照抄 rect 做 overlay 上下，虛線框頂衝到畫面最頂、底沉到播放器下面，淨左右啱；修法左右照跟 panel 兩邊、上下夾 panel ∩ .main-col 可見區 ∩ 視窗再內縮 6px，right/bottom 清 auto 免過度約束，拖緊捲動嗰陣邊界跟住更新。預覽圖：~/workspace/music-player-drop-insert-preview.png（範例繪製，唔係真 app render）。更新日誌 1.0.22 加修復項（冇例子）；BUILD_WINDOWS 驗收項 98。驗證：node --check 三檔、定案/專輯邊界/邊界夾取模擬。Windows 未確認。ui_V1 快照凍結，index-ui-v2 已同步。**唔好推 GitHub、唔好打 tag、唔好打包 zip**——等用戶 final confirm。
