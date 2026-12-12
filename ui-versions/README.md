# UI 版本快照

呢度留低播放器介面嘅舊版本快照，等之後改 UI 改得唔啱嗰陣，可以返返去之前嗰版。

## UI v1（第一版，程式入面叫 ui_V1）

- 檔案：`index-ui-v1.html`，係 v1.0.6 嗰陣 `src/index.html` 嘅完整副本
  （主列表有專輯欄、兩步歌詞搜尋、Spotify 式隨機佇列嗰一版介面，
  連埋「設定 → 介面版本」頁——嗰頁入面呢一版 UI 就係叫 **ui_V1**，
  快照已同步到包含呢頁嘅最終版）。v1.0.11 起 ui_V2 出咗，ui_V1 快照由嗰陣起凍結，唔再覆寫。
- 程式入面切換介面版本去「設定 → 介面版本」；呢度嘅快照係還原副本，
  兩樣嘢唔衝突：切換頁係俾之後嘅新 UI 版本用，快照係改壞咗嗰陣
  返返嚟 ui_V1 嘅留底。
- 同一狀態亦有一個 git tag：`ui-v1`，指向包含呢版 UI 嘅 commit。
- 呢個資料夾嘅檔案**唔會俾程式載入**，純粹係留底，唔影響 build。

## 點樣還原去 UI v1

方法一（最簡單，淨係還原介面檔案）：

將 `ui-versions/index-ui-v1.html` 複製去 `src/index.html`，覆蓋現有檔案，
再重新 build / 發佈就得。注意：咁樣會連 `src/index.html` 入面之後加嘅
非 UI 功能一齊還原走，所以還原之前最好先確認之後嗰啲改動係咪真係唔要，
或者只係將 UI 相關部分（CSS 同 HTML 結構）搬返過去。

方法二（用 git tag 還原成個 project 去嗰一刻）：

```powershell
git checkout ui-v1
```

咁會將成個 project 切換去 UI v1 嗰個 commit 嘅狀態。睇完想返返最新版，
就 `git checkout main`（或者你而家用緊嗰條 branch）。

淨係想攞返嗰一版嘅介面檔案、唔郁其他嘢，可以：

```powershell
git show ui-v1:src/index.html > src/index.html
```

## UI v2（第二版，程式入面叫 ui_V2）

- 檔案：`index-ui-v2.html`，係 v1.0.11 加入 ui_V2 嗰陣 `src/index.html` 嘅完整副本。
- ui_V2 同 ui_V1 喺同一個程式入面共存：設定 → 介面版本切換，預設 ui_V1。
  ui_V2 主列表按專輯分組（專輯標題行、左邊大封面、右邊逐首歌，
  撳專輯標題全選成張專輯）；可收起側欄同頂欄導航（< > 重新整理 設定、
  滑鼠側鍵 M4/M5）兩個版本共用。功能改動所有 UI 版本同時生效。
- 之後 ui_V2 再改版面，快照跟住同步呢個檔案；ui_V1 快照保持凍結。
