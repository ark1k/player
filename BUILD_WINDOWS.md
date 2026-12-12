# 在 Windows 上 Build Music Player

> 本專案**沒有**預先產出的 .exe。請在 Windows 電腦上按以下步驟 build，
> 產出的安裝程式在 `src-tauri/target/release/bundle/nsis/`。

## 需求

1. **Windows 10 / 11**（64 位元）
2. **WebView2**：Windows 11 內建；Windows 10 大多已隨 Edge 安裝。
   未安裝時，安裝程式會用 downloadBootstrapper 自動下載。
3. **Rust**：https://rustup.rs/ 下載 `rustup-init.exe`，安裝時選預設即可。
   安裝後重開終端機，確認 `cargo --version` 有輸出。
4. **Node.js 18+**：https://nodejs.org/（LTS 版），確認 `node --version`。
5. **Visual Studio Build Tools**（Rust 在 Windows 需要 MSVC 連結器）：
   https://visualstudio.microsoft.com/visual-cpp-build-tools/
   安裝時勾選「C++ build tools」與 Windows SDK。
   亦可安裝完整 Visual Studio Community，工作負載選「Desktop development with C++」。

## Build 步驟

```powershell
# 1. 進入專案目錄
cd music-player-windows

# 2. 安裝 Tauri CLI（只需一次）
npm install

# 3. 開發模式（即改即試，熱重載前端）
npm run tauri dev

# 4. 正式打包（產出 .exe 安裝程式）
npm run tauri build
```

產出位置：

```
src-tauri\target\release\bundle\nsis\Music Player_1.0.4_x64-setup.exe
src-tauri\target\release\music-player.exe   # 免安裝執行檔
```

安裝後首次啟動：
- 按「加入整個資料夾」，在原生對話框選取音樂資料夾（可多選資料夾、
  包括子資料夾），程式會以 Rust 掃描並建立索引；之後重開會自動記住
  歌庫、播放清單與設定。亦可以直接將檔案或整個資料夾拖放到程式視窗
  加入（拖放由 Tauri 原生處理，不會彈出上傳確認，檔案與資料夾都得，
  單首加入的歌亦會即時寫入音樂庫）。
- 視窗是無邊框的：右上角 ✕ 會直接結束整個程式；迷你播放器是獨立視窗，
  與主視窗同步，滑鼠移到上面會顯示固定、展開與關閉按鈕。
- Discord：先在 Discord 桌面版開啟，再於「設定 > Discord」填入 Client ID，
  按「連接 Discord」；連接狀態會如實顯示。

## 更新流程（之後 fix bug / 加功能）

1. 改 code（前端改 `src/`，後端改 `src-tauri/src/`）。
2. `npm run tauri build` 重新打包。
3. 安裝新版即可；音樂庫、播放清單、設定存在 `%APPDATA%\Music Player\`，
   更新不會清除，歌曲本身亦不會被移動或複製。

## 自動更新（v1.0.1 起，GitHub Releases）

倉庫：**https://github.com/ark1k/player**（public，成個公開——code 同
release 都喺呢一個 repo，repo 名就叫 `player`）。

程式已內置 Tauri updater，端點係
`https://github.com/ark1k/player/releases/latest/download/latest.json`，
公開鑰匙已寫入 `src-tauri/tauri.conf.json`。開機 5 秒後靜默檢查一次，
設定 → 說明亦有「檢查更新」掣；有新版會彈 toast，確認後下載安裝並
提示重開。歌庫 / 播放清單 / 設定唔會因為更新而唔見。

**更新器未正式生效住**，要完成以下步驟先得：
1. 用戶（ark1k）喺 GitHub 開一個叫 `player` 嘅 **public** repo。
2. 將呢個 project 推上去（`git push`）。
3. 喺 repo Settings → Secrets and variables → Actions 加入
   `TAURI_SIGNING_PRIVATE_KEY`（私人鑰匙全文，喺工作區
   `music-player-windows-updater-private.key`，**千祈唔好公開、唔好放入
   repo、唔好喺對話貼出嚟**）同 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
   （留空，今次把鑰匙冇設密碼）。
4. 打一個版本 tag 再 push（例如 `git tag v1.0.4 && git push origin v1.0.4`），
   `.github/workflows/release.yml` 會喺 Windows runner 上 build NSIS 安裝
   程式，發佈去 GitHub Releases，同時產生 updater 要嘅 `latest.json`。
5. **第一次發佈嗰個版本都要人手安裝一次先**（由 Release 下載 NSIS 安裝
   程式），之後先識自己更新。每次出新版，記得將 `src-tauri/tauri.conf.json`、
   `src-tauri/Cargo.toml`、`package.json` 嘅版本號一齊加（例如 1.0.1 → 1.0.2），
   否則更新器唔會認到新版。

未發佈過任何版本嗰陣，更新檢查會優雅失敗：說明頁顯示「尚未設定更新
伺服器」，唔會 crash、唔會 hang。

## 常見問題

- **本機 build 最尾出現 `A public key has been found, but no private key. Make sure to set TAURI_SIGNING_PRIVATE_KEY`，Build FAILED**：唔使擔心，呢個唔係你部機有問題。`tauri.conf.json` 入面有 updater 公開鑰匙，加上 `bundle.createUpdaterArtifacts: true`，所以 build 嗰陣會嘗試簽 updater 檔案；但私人鑰匙**只係**放喺 GitHub Secrets（`TAURI_SIGNING_PRIVATE_KEY`）畀 release workflow 用，唔會放喺你部機、唔會放喺 repo、唔會放喺 install.bat。`install.bat` 而家會用 `src-tauri/tauri.local.conf.json`（`{"bundle": {"createUpdaterArtifacts": false}}`）覆寫設定，本機 build 唔會再簽 updater 檔案，亦唔需要私人鑰匙；萬一仍然見到呢句錯但安裝程式已經出咗，install.bat 會檢查 `src-tauri\target\release\bundle\nsis\Music Player_*_x64-setup.exe` 係咪存在，存在就當成功，直接行嗰個安裝程式就得，**唔使再跑多次 install.bat**。GitHub release workflow 唔受影響：佢唔用呢個覆寫，繼續用 secret 簽名，release 先會有 `latest.json` 同 `.sig`。千祈唔好為咗本地 build 而將私人鑰匙放喺本機環境變數或者放喺 project 入面。
- **`cargo` 找不到**：重開 PowerShell，或確認 `%USERPROFILE%\.cargo\bin` 在 PATH。
- **linker `link.exe` 找不到**：未安裝 Visual Studio C++ build tools，見上方需求 5。
- **WebView2 缺失**：安裝程式會自動下載；亦可手動安裝 Evergreen Bootstrapper。
- **防毒軟件攔截**：未簽署的自用程式可能被 SmartScreen 提示，選「更多資訊 > 仍要執行」。
- **播唔到歌 / 全部 --:-- / 0:00**：播放失敗時去「設定 → 說明 →
  播放診斷」，會顯示錯誤碼、格式支援情況、完整來源網址與檔案路徑，
  影低佢。舊版（blob URL）播唔到歌的問題已修：Windows 版改用 asset 協定播放。
  若診斷顯示 `Media load rejected by URL safety check` 而
  `canPlayType flac="probably"`，係 CSP 擋住咗 `http://asset.localhost`
  （Tauri 在 Windows 預設用 http，唔係 https）——呢個已在
  `tauri.conf.json` 修好，重新跑 `install.bat` 打包安裝新版即可。
  診斷的磁碟機字母（例如 `F%3A`）放大睇係完整嘅，唔係唔見咗。
- **關閉程式後歌唔見咗**：已修。舊版單首加入的歌只讀標籤不寫庫、
  播放清單 / 設定只存在記憶體；現在加入即寫庫、每次改動即寫庫，
  重開後歌庫、讚好的歌曲、播放清單、設定與上次播放的歌曲都會還原。
  若重開後仍然唔見，請檢查是否用緊舊版 .exe（重新跑 `install.bat`
  打包安裝），以及歌曲檔案是否被移動或改名。
- **拖放檔案彈出「上傳到此網站？」**：已修。Tauri 下拖放不再走瀏覽器，
  改由原生路徑處理，不會再彈出上傳確認；資料夾與單個檔案都支援。
- **拖放檔案 / 資料夾入去冇反應**：再修（第三輪）。拖放後去「設定 →
  說明 → 拖放診斷」：如果有顯示收到幾多條路徑、第一條路徑係咩，即係
  事件有入到，睇埋處理結果就知邊度斷；如果拖放後診斷完全冇變，即係
  事件根本未入到程式（請連同 Windows 版本、拖放來源一齊影低話返）。
  瀏覽器層收到拖放而原生路徑未攔截時，家下會彈 toast 講明；已在歌庫
  的資料夾重拖亦會有 toast「已加入 X 首（新增 0 首）」，唔會靜靜哋
  唔出聲。若仍然冇反應，請確認用緊新版 .exe（重新跑 `install.bat`）。
- **視窗拉唔郁 / 頂欄撳唔到最小化、最大化**：已修。拖動區係頂行中間
  成個空位（唔只係標題字），撳住拖就郁；最小化 / 最大化每次撳都重新
  攞視窗，攞唔到就改行 Rust 指令。全屏播放頁已由標題列下面開始，頂部
  的收起掣 / 歌詞 / 接下來分頁唔再被標題列蓋住。
- **格式顯示「1 kbps」**：已修。舊版將 kbps 當 bps 再除 1000；新版
  直接用返個值，舊庫記錄重開重掃時會自動修正返 ~1000 kbps。
- **迷你播放器 0 首歌 / 讀唔到主視窗播緊咩**：已修。迷你視窗現與主視窗
  經 Tauri 事件同步（`mp-state` / `mp-command`），顯示同一首歌與進度。
  迷你播放器家下係細橫條（封面、歌名 / 歌手、讚好、上一首 / 播停 /
  下一首，進度線喺頂邊），視窗高度固定 64px、淨係可以橫向拉闊；
  滑鼠移到上面會向左展開並顯示釘住 / 展開 / 關閉。
- **媒體鍵冇反應（例如 Wooting Fn+K）**：再修。Rust 全域媒體鍵註冊
  結果同最後一次收到的媒體鍵，家下去「設定 → 說明 → 媒體鍵診斷」
  睇到；前端亦補上 `mediaSession.playbackState` 同停止 handler，
  Windows 經 SMTC 派發媒體鍵嗰陣會認到呢個 app 係使用中嘅媒體工作階段。
  播緊歌嗰陣撳 Fn+K 應該即刻暫停；背景 / 最小化時亦一樣。
- **縮細視窗穿版 / 重疊 / 出 scrollbar**：已修。底部播放器改為永遠
  單行（歌名截斷、次要按鈕逐級收起、音量 slider 在 1100px 以下收起），
  側欄 760px 以下預設完全收起，頂欄漢堡掣開 / 關側欄抽屜。
- **主播放掣同時見到 ▶ 同 ❚❚**：已修。圖示開關改為單一 `.playing`
  class，CSS 保證只顯示其中一個。
- **循環掣預設有「1」**：已修。「1」徽章預設由 CSS 收起，只有單曲
  循環先顯示。
- **輸出裝置掣同音量掣同一個喇叭圖示**：已修。輸出裝置掣改用喇叭 +
  裝置圖示，音量掣繼續用喇叭圖示。
- **視窗拉大拉細 UI 唔跟住變**：已修，主畫面改為流式寬度，最小視窗
  改為 720×480；拉細到 1100px 以下側欄會收窄，900px 以下側欄改為
  頂部排列，700px 以下歌名會截斷、底部播放器會換行。
- **Discord 連不上**：確認 Discord 桌面版已開啟、Client ID 正確；
  程式會顯示「Discord 未開啟」而非假裝成功。
- **底部播放器上面有兩條唔認得嘅黑線**：已修。係全屏播放頁底邊同播放器
  頂邊之間一條由頁面底色組成嘅罅（舊版 overlay 底邊依賴 JS 量度嘅播放器
  高度，差幾個 px 就露餡，仲要俾進度線一分為二）；而家 overlay 直接貼滿
  成個視窗，底邊唔再依賴量度，播放器頂邊亦刪咗邊框同向上陰影。
- **視窗頂部拉唔郁**：已修。標題列而家係透明覆蓋式（內容鋪到視窗最頂邊），
  中間成片空白係拖動區（`data-tauri-drag-region`），右上角三粒掣喺拖動區外面
  兼有 `.tb-nodrag` 標記；mousedown 會先試 JS `startDragging()`，失敗改行 Rust
  `start_drag_cmd`（最大化嗰陣先還原再拖）。撳住視窗最頂部空白位就拖得郁。
- **拖放後要手動 refresh 先見到歌**：再修（根因已搵到）。主 script 用
  `"use strict"`，`handleDroppedResult` 入面 `__lastHandledDropAt = now`
  嗰個變數從來冇 `var` 宣告——嚴格模式下拋 `ReferenceError`，喺合併
  之前就死咗，所以每次拖放都係「Rust 收到、診斷有反應、歌單唔出」
  （用戶截圖嗰句「收到拖放：1 條路徑」正正係診斷輪詢發嘅 toast，唔係
  合併路發嘅）；輪詢嘅 5 秒後備重讀讀同一個未宣告變數一樣拋錯。而家
  正式宣告返個變數，前端收到 `tauri://drag-drop` 即刻行 command 路
  合併 + 渲染，唔再等 2.5 秒等 Rust `mp-drop-done`；兩路之間用 2 秒
  簽名去重。拖放應該要：有 toast「已加入 X 首」+ 歌即刻喺歌單出現。
- **右邊 scrollbar 成日喺度 / 睇唔到**：已改。預設隱藏，滑鼠移到程式上面先以
  幼身出現，移到 scrollbar 本身上面變粗（.25s 過渡）；歌詞區 scrollbar 繼續
  隱藏，滾輪 / 觸控捲動唔變。
- **右邊 scrollbar 有黑色邊**：再修。舊版 `::-webkit-scrollbar` 闊 10px 常駐
  佔位，透明軌道透出頁面近黑色底色，睇落就係一條長期存在嘅黑邊。而家預設
  闊度 0（唔佔位、唔透底色），滑鼠移到可捲區域上面先變 8px 軌道 + 幼 thumb，
  再移到 thumb 上面變粗；thumb 本身係淡灰，軌道透明、無邊框、無陰影。
- **設定掣撳唔到（尤其設定入面）**：再修。標題列 z-index 200 高過設定視窗
  （z-index 90），成條 34px 頂帶會擋住設定視窗頂部（頂邊只係 3vh）。
  而家標題列本身 `pointer-events:none`（拖動區同右上角掣各自開返），設定
  視窗升到 z-index 300、歌詞編輯器 310、加入清單面板 290。
- **視窗頂部拉唔郁**：再修（根因已搵到）。舊版 `doStartDrag()` 先 await
  `isMaximized()` 回來先叫 `startDragging()`，中間已經過咗 mousedown
  手勢時限，WebView2 當咗普通點擊。而家最大化狀態改用快取，mousedown
  同步叫 `startDragging()`；標題列唔再等 `__TAURI__` 注入先顯示。
- **較完設定下次開又唔記得（例如音量）**：再修。三重問題：(1) 設定還原只喺
  `mp-native-ready` 派發先跑，而橋接只喺音樂庫載入成功先派發——載入失敗
  嗰陣事件永遠唔嚟，音量之後一路唔 save；而家載入失敗都派發事件，前端
  3 秒後備再試、失敗 1 秒重試最多 10 次。(2) 關閉嗰陣 Rust 直接 `exit(0)`，
  beforeunload 未必跑得到；關閉先發 `app-closing` 等前端 flush 400ms 先
  exit，關閉掣先 flush 再等 150ms，音量鬆手嗰下即刻寫庫。(3) 儲存失敗
  以前靜靜吞咗；而家失敗會彈 toast + 寫入「設定 → 說明 → 設定儲存」診斷行，
  成功會顯示最近一次儲存時間 / 次數。
- **清空歌庫重開後又出現返**：再修。`clear_library()` 只刪 tracks + 播放清單，
  唔刪 `folders` 表，啟動重掃已知資料夾會將歌全部加返。而家清空一併刪
  folders（已加測試）。
- **全屏播放頁捲到背後歌單**：已修。開全屏嗰陣主畫面鎖住唔可以捲動
  （`body.np-open` + `overflow:hidden`），收起先還原；全屏頁自己嘅歌詞區
  仍然可以捲。
- **歌詞喺邊？編輯咗嘅歌詞存去邊？**：程式啟動嗰陣喺 exe 目錄建立 `lyrics`
  資料夾（例如 `D:\Downloads\music-player-windows\lyrics\`）；寫唔入
  （例如 Program Files）就改用 `%APPDATA%\Music Player\lyrics\`，實際路徑
  喺「設定 → 說明 → 歌詞資料夾」睇到。**上網搵返嚟嘅歌詞唔寫檔**；淨係撳
  「編輯歌詞」儲存 / 「匯出歌詞」嗰陣先寫入中央 `.lrc` + 資料庫快取。
  檔名一般係 `歌手 - 歌名.lrc`，同名唔同資料夾嘅歌會自動改用
  `歌名__短 hash.lrc`，唔會共用一個檔。

## 驗證記錄

- Linux VM：Rust 工具鏈已安裝（cargo 1.100.1，`rustup` minimal profile）。
- `node --check src/tauri-bridge.js`：通過。
- `node --check src/performance.js`：通過。
- 主腳本語法檢查（抽出 `src/index.html` 內聯腳本，`node --check`）：通過，
  包括切歌閃爍修正（`updatePlayingRows` / `updateRowDuration`）。
- `cargo check`（Linux VM，安裝 libgtk-3-dev / libwebkit2gtk-4.1-dev 等系統庫後）：
  **通過**（只有 7 個 dead-code 警告，均為預留的公開輔助函數）。
  過程中修正的真實錯誤：tauri.conf.json 語法錯誤、缺少 `protocol-asset`
  feature、圖標非 RGBA、Activity 缺少 Deserialize、WindowEvent::Minimized
  不存在（改用 Resized + is_minimized）、全域媒體鍵借用衝突、
  lofty `TaggedFileExt` 未引入、sysinfo `refresh_cpu` 改名、
  檔案監看執行緒的 State 借用期問題（改用 Arc）。
- `cargo build`（Linux）：**成功**，5 分 31 秒，產出 Linux debug 執行檔
  `target/debug/music-player`（284 MB，debug 版，未剝離符號；僅供驗證編譯，
  不是 Windows .exe，不能在 Windows 執行）。Windows 發行版仍需在 Windows
  執行 `npm run tauri build`（NSIS 安裝程式，約 5–10 MB）。
- **播放修正（2026-12-11）**：`cargo check` 通過（7 個舊有 dead-code 警告，
  無新增）；`cargo test` 3 項通過——掃描無效 FLAC 不崩潰且回傳歌/圖/歌詞、
  內嵌封面路徑按歌曲雜湊決定、SQLite 新欄位（取樣率/位深/位元率/封面路徑）
  寫入讀回及舊庫遷移。`node --check` 通過（tauri-bridge.js、performance.js、
  index.html 主腳本）。**未驗證**：Linux VM 沒有真 FLAC、沒有 Windows /
  WebView2，所以 asset 協定實際播歌、WebView2 的 FLAC 解碼、原生對話框、
  視窗拉大拉細的實際效果，必須在 Windows 用真檔案驗證（見下）。
- 完整 Windows 打包請在 Windows 執行 `npm run tauri build`。

## 在 Windows 上驗收（請按此測試）

1. 用 `install.bat` 重新打包並安裝新版（舊版歌庫在 `%APPDATA%\Music Player\`
   內，更新不會清除；如想由零測試，可先備份再刪除該資料夾）。
2. 按「加入整個資料夾」，在原生對話框選一個有 FLAC 的資料夾。
   應見到歌曲逐首出現、每首時長不再是 `--:--`（Rust 已由標籤讀出時長）。
3. 雙擊一首歌：應立即播放，底部顯示目前時間 / 總長，不再出現
   「目前使用的瀏覽器無法播放此檔案格式」。如仍失敗，去「設定 → 說明 →
   播放診斷」，影低錯誤碼與 canPlayType 一行。
4. 關閉程式再重開：歌庫應直接出現，不用重新加入（之前版本重開後是空的）。
5. 將視窗拖細到約 720px 闊、再拉大：側欄應收窄、歌名應截斷而非溢出、
   底部播放器應換行而非裁走控制鍵；拉到 500px 以下控制鍵應縮小。
6. 拖動視窗：撳住視窗最頂部中間空白位（透明標題列），成個視窗應該跟住
  滑鼠郁；最大化嗰陣撳住頂部亦應該還原再拖郁。撳右上角最小化 / 最大化 /
  關閉，應該各自正常運作（關閉會直接結束程式）。
7. 開全屏播放頁：封面模糊背景應該由視窗最頂邊開始，喺透明標題列下面透出嚟；
  頁頂唔應該再有一條主畫面歌單行透出嚟嘅空隙；底部播放器上面唔應該再有
  唔認得嘅黑線。
8. 拖放即時出現：由檔案總管拖一個 FLAC 資料夾 / 單一檔案入主視窗，歌應該
  即刻出現喺歌單（歌數即時更新），唔使手動 refresh；再拖一次同一個資料夾，
  應該顯示「已加入 X 首（新增 0 首）」。
9. Scrollbar：滑鼠移開程式嗰陣右邊唔應該見到 scrollbar；滑鼠移到程式上面，
  scrollbar 以幼身出現；滑鼠移到 scrollbar 本身上面，應該變粗。
10. 歌詞編輯：播一首有歌詞嘅歌，開歌詞頁，撳「編輯歌詞」，改其中一行歌詞，
    撳儲存——toast 會話返存咗去邊，歌詞即刻更新。關閉程式再重開同一首歌，
    改過嘅歌詞應該仲喺度。再去中央 `lyrics` 資料夾，應該搵到對應嘅 `.lrc` 檔。
11. 歌詞匯出：播一首上網搵返嚟嘅同步歌詞（未編輯過），撳「匯出歌詞」——toast
    會話返存咗去邊，去 `lyrics` 資料夾應該搵到 `.lrc` 檔；重開程式，呢首歌
    應該直接讀中央 `.lrc`，唔使再上網搵。
13. v1.0.3 更新檢查驗收：去「設定 → 說明」撳「檢查更新」，應該顯示「尚未發佈任何版本」，唔應該再出現「Command plugin:updater|check not allowed by ACL」。同時確認主程式仍然正常：掣撳到、視窗拖得郁、播到歌。
14. v1.0.4 驗收（scrollbar / 主題 / 封面主色）：
    - 開「設定」，用滾輪捲設定面板——背後主畫面歌單唔應該郁；閂咗設定之後，主畫面應該捲得返。
    - 歌單捲到最底再捲返上頂，留意歌名文字：scrollbar 出現 / 消失嗰陣，文字唔應該左右移位；滑鼠移到程式上面，右邊會出現一條幼身白色圓角 scrollbar（參考片 2 嗰款），移到 scrollbar 上面會變粗少少。
    - 去「設定 → 主題」：7 個背景主題圓圈同 6 個主色圓圈全部應該顯示返自己嗰隻色（唔係空心圓），撳一個主題 / 主色會即刻生效，選中嗰個會有粗粉紅圈。撳完關閉程式再重開，揀咗嘅主題 / 主色應該仲喺度，唔會打回原形。
    - 播兩首封面顏色唔同嘅歌，開全屏播放頁：底部進度條、播放掣同亮起嗰行歌詞嘅顏色應該跟住封面變；閂咗「播放頁跟隨封面主色」開關，就應該用返主題主色。去「設定 → 說明 → 封面主色」睇下診斷行講咩。
15. v1.0.4 自動更新驗收：v1.0.4 嘅 GitHub Release 應該要有 3 樣嘢——`Music.Player_1.0.4_x64-setup.exe`、`latest.json`、`Music.Player_1.0.4_x64-setup.exe.sig`。裝咗 1.0.3 嘅舊版開機 5 秒後應該彈出更新提示（或者去「設定 → 說明」撳「檢查更新」，應該見到有新版，唔應該再話「Could not fetch a valid release JSON」）。
16. v1.0.5 驗收：
    - 自訂背景圖：去「設定 → 主題」揀一張自訂背景圖，關閉程式再重開——張圖應該仲喺度。撳一個主題 preset，背景圖應該即刻換走；再揀過一張自訂圖，preset 應該變返「自訂」。自訂純色背景同自訂主色都用同樣方法試一次（改完關閉再重開，應該仲喺度）。
    - Discord：先開 Discord，再開播放器；去 discord.com/developers 開一個 Application，將 Client ID 填入「設定 → Discord → Client ID」，Discord「設定 → 活動隱私」開「將目前活動顯示為狀態訊息」。播一首歌，Discord 個人檔案 / 活動應該顯示歌名同歌手；暫停嗰陣狀態應該跟住變。去「設定 → 診斷 → Discord 連接」睇下連接狀態（未填 Client ID / Discord 未開機會寫明原因）。
    - Scrollbar：歌單捲到最底，睇底部播放器上面仲有冇 scrollbar 底色穿透出嚟——應該完全冇，條 scrollbar 停喺播放器頂緣。捲返上頂，文字唔應該左右移位。
    - 效能：開「設定 → 效能」，每個選項上面應該有一行簡短解說（講佢係做咩、開咗有咩效果）；主畫面唔應該多咗字。
    - 拖放：拉一個檔案 / 資料夾入去，拖放提示（粉紅虛線框）應該淨係喺歌單內容區，唔蓋頂部功能掣；放開滑鼠之後提示應該即刻消失，歌即刻出現。
    - 媒體鍵：用 Wooting Fn+K 暫停 / 下一首，應該唔再彈「無法播放此檔案格式」toast，歌正常轉；連撳兩下都唔應該跳兩首。
    - 診斷頁：開設定，應該有新嘅「診斷」頁，播放診斷 / 拖放診斷 / 媒體鍵診斷 / 設定儲存 / 封面主色 / 歌詞資料夾 / 更新檢查 / Discord 連接全部喺嗰度；說明頁淨係得一般說明。檢查更新掣淨係喺診斷頁，唔會兩邊都有。
    - 標題列設定掣：上面 taskbar 最小化隔離應該有個齒輪，撳落去開到設定；原本歌單右上角「設定」掣仲喺度。
    - 底部歌名：播一首歌名好長嘅歌，底部播放器歌名同歌手名應該自動截斷變「…」，唔會穿到隔離啲掣；縮細視窗再睇一次；滑鼠停喺歌名上面應該顯示全名。
    - 進度條：播一首歌，撳進度條跳去中間，進度條應該即刻繼續向前行，時間正常跳；唔應該停喺撳嗰個位唔郁。
    - 迷你播放器：撳底部迷你播放器掣，主視窗應該收起，淨係得返迷你播放器喺畫面度。迷你橫條排版：左邊封面、歌名（「…」收起）+ 歌手名、愛心、上一首 / 播放 / 下一首、底部一條幼進度線，頂部唔應該有標題列遮住。拉視窗邊應該淨係打橫拉得郁，拉唔到高矮。滑鼠 hover 迷你播放器，應該出現一個小黑框，入面有釘選 / 放大 / 關閉三個掣；移開滑鼠就收起。撳放大，主視窗應該返返出嚟（開埋全屏播放頁）；撳關閉，主視窗都應該返返出嚟；撳迷你視窗 ✕，主視窗一樣返返出嚟。播歌 / 暫停 / 轉歌應該同主程式同步。
    - v1.0.5 補修（E0277）：Discord named pipe 嘅 `PipeStream` 原本包住 raw HANDLE，Windows build 會話 `*mut c_void` 唔係 `Send` 而失敗；已改存 `OwnedHandle`，行為不變。呢個錯 Linux 驗唔到，GitHub release workflow 成功先算真正修好。
17. v1.0.6 驗收：
    - 兩步歌詞：播一首 cover 歌（歌手標籤同原作者唔同）——應該搵得到原版歌詞；再播一首歌名好常見嘅歌（例如「Remember」），唔應該入咗另一首同名歌嘅詞。
    - 專輯欄：主列表每一行中間應該顯示專輯名（檔案有專輯標籤先有，冇就留空，唔會有 placeholder 字）；縮細視窗，專輯欄應該先收窄、再隱藏，歌名同右邊掣唔應該被擠壓或重疊。
    - 隨機佇列：播緊一首歌嗰陣開隨機——首歌唔應該俾切走；撳下一首 / 上一首，應該沿住同一份佇列行（上一首要返到啱啱播嗰首，播咗超過 3 秒按上一首就重播目前呢首）；開「接下來播放」，顯示嘅次序應該就係實際會播嘅佇列。開隨機但唔開循環（循環掣熄咗），播到佇列尾應該自動重新洗牌繼續隨機播落去、唔會停，第一首唔應該係啱啱播完嗰首；手動撳下一首去到佇列尾一樣繼續隨機；接下來清單應該顯示新一輪實際次序。開全部循環，播到佇列尾應該繞返去同一份佇列第一首；閂隨機，之後應該跟返原本歌單次序、由目前歌曲位置繼續；再開隨機，應該生成一份新佇列，目前播緊嗰首唔會俾切走。媒體鍵下一首 / 上一首一樣要跟佇列行。
    - UI v1 快照：project 入面應該有 `ui-versions/index-ui-v1.html` 同 `ui-versions/README.md`，README 有寫點樣還原去 UI 第一版。
    - 介面版本頁：開設定，左邊「外觀」組應該有「介面版本」頁；入去應該見到 **ui_V1** 一個選項，顯示為已選中（「目前使用」徽章 + 剔號），撳佢唔應該改變任何外觀；完全關閉程式再重開，返去設定 → 介面版本，ui_V1 應該仍然係選中狀態，介面個樣同之前一模一樣。
    - 右邊黑 bar：用自訂背景圖開程式，睇視窗最右邊——唔應該再有黑色直條，背景圖應該去到右邊緣；捲動歌單，hover 嗰陣幼身 scrollbar 照樣出現，文字唔應該移位，捲到底條 scrollbar 亦唔應該穿透到底部播放器。
    - 更新安裝：程式開住（迷你播放器都開埋）嗰陣喺程式入面更新——唔應該再彈「Error opening file for writing」Abort / Retry / Ignore，更新應該自己完成並重新開啟；手動行 setup.exe 覆蓋安裝一樣唔應該彈嗰個框，唔使用工作管理員。
    - 標題列拖動：啱啱開程式、未拉過視窗大小之前，即刻撳住最上面條標題列拖——視窗應該即刻郁，唔使先 resize 一次；最小化 / 最大化 / 關閉 / 齒輪掣照樣撳到。
    - 大歌庫效能：1010 首歌嗰陣撳隨機，應該即刻有反應、唔再 lag 一陣；搜尋打字、捲動歌單、轉歌、撳心形應該順暢；開「接下來播放」顯示次序正確。
    - 歌詞掉幀：開歌詞頁播一陣，閂咗全屏頁（或者切去封面頁）等一兩分鐘，再開返歌詞頁——應該即刻跳到播緊嗰句，唔好長距離捲過去、唔好卡一下；之後逐句跟住唱平滑捲動、光暈、撳歌詞行跳時間照舊。
    - 效能頁：開設定 → 效能，資源讀數、每個選項嘅解說同開關應該齊全；每個開關都撳得到、即時生效；完全關閉程式再重開，開關狀態應該記得。
18. v1.0.8 驗收：
    - 背景主題：開設定 → 主題，逐個撳背景主題圓圈（星夜紫 / 櫻粉夢 / 深海藍 / 森林綠 / 日落橙 / 純黑夜 / 晨光白），背景應該每次都即刻跟住變，選中圈跟住移；完全關閉程式再重開，應該保留最後揀嗰個主題。
    - 自訂背景圖：撳「以自選圖片作為背景」揀一張圖，應該即刻套用；唔撳「移除圖片」，直接再揀另一張圖，應該即刻換做新圖；完全關閉再重開，應該保留新圖；撳「移除圖片」，應該退返之前揀過嘅主題（唔係永遠跳返星夜紫）。揀完圖再撳任何主題圓圈，背景應該即刻變返該主題；撳自訂純色、再撳主題、再揀圖，任何次序都應該以最後一次選擇為準。
    - 羅馬拼音歌詞：播一首歌名有假名、而 LRCLIB 淨係用羅馬拼音登記嘅日文歌，應該搵得到歌詞；播一首同名但唔同歌（時長差好遠），唔應該入錯另一首嘅詞。
    - 行尾控制：主列表冇 hover 嗰陣，每行行尾應該見到心心同 X，唔見「…」；滑鼠 hover 上一行，「…」應該喺成行最右邊、X 隔離出現，歌名 / 心心 / X 唔應該移位跳動；移開滑鼠「…」消失。
    - 加入播放清單：撳一行嘅「…」→「新增至播放清單」，應該開 sheet（尋找播放清單、＋新播放清單、已儲存在清單連封面 / 歌數）；撳一個清單，首歌加入、綠剔出現；再撳一次，移除、綠剔消失；搜尋同新建清單（建立並加入）照用。
    - 多選：Ctrl+click 揀幾首、Shift+click 揀一段範圍，揀中行應該有明顯樣式；喺其中一行撳「…」→「新增至播放清單」，撳一個清單應該成批加入（部分已入嗰陣係半剔，撳一下補齊；全部已入係綠剔，撳一下成批移除）。普通單擊應該清走多選淨揀一首，雙擊照舊播放。
    - 「…」選單四項：選單應該只得新增至播放清單、從此播放清單移除、從「讚好過的歌曲」移除、新增至佇列四項，撳出面 / Esc / 捲動應該閂埋，近視窗邊唔應該出界。喺播放清單畫面「從此播放清單移除」應該移走首歌（多選成批）；全部歌曲畫面呢項應該係灰色撳唔到。讚好嗰項應該加 / 移除到「讚好的歌曲」。「新增至佇列」之後撳下一首（或者等播完），應該播啱啱排入嗰首（開隨機嗰陣都一樣）；接下來清單應該顯示佢排喺目前歌曲之後。
12. v1.0.2 撳掣 / 拖動驗收（最重要）：開程式就應該見到頂部有透明標題列
    （Music Player 字樣 + 右上角最小化 / 最大化 / 關閉）。撳住頂部中間空白位
    拖郁視窗；撳「加入歌曲」「加入整個資料夾」「設定」，全部應該有反應；
    撳設定入面任何一個開關 / slider 都應該撳到；撳底部播放掣、撳歌單行，
    全部應該正常。如果仲係咩都撳唔到，唔好再試其他嘢，直接話返俾我哋知。
