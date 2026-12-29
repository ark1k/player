/* tauri-bridge.js — Windows 原生橋接層（Tauri v2）
 *
 * 不改動 v18 介面本身，只在外層接駁原生能力：
 * 1. 持久化：設定 / 播放清單 / 音樂庫路徑經 Rust 存入
 *    %APPDATA%/Music Player/library.db（SQLite），重開後保留。
 *    網頁版是 session-only，Windows 版不是。
 * 2. 音樂庫掃描：呼叫 Rust scan_folder_cmd 遞迴掃描，讀取 FLAC/MP3
 *    等標籤（取樣率 / 位元深度 / 位元率 / 時長），只存路徑+標籤，
 *    絕不複製音訊檔案。封面配對沿用 v18 的嚴格資料夾範圍規則
 *    （img.folder === track.folder）。
 * 3. Discord：前端原本嘗試連 127.0.0.1:6463 會被瀏覽器擋下；
 *    Windows 版改由 Rust 原生 RPC 連接，播放/暫停/切歌時更新，
 *    背景時最多每 15 秒一次。連接狀態如實回報，不假裝成功。
 * 4. 迷你播放器：經 Rust 開關第二個獨立視窗（alwaysOnTop 可在設定控制）。
 *    迷你視窗與主視窗載入同一份 index.html，但狀態不同步會各自為政；
 *    同步改由 Tauri 事件做：主視窗發 mp-state，迷你視窗收；迷你視窗
 *    的按鈕發 mp-command 回主視窗（見 src/index.html 的同步層）。
 * 5. 媒體鍵：後端收到全域媒體鍵後經 performance.js 轉發；舊版轉發用
 *    合成 KeyboardEvent 但只填 key 不填 code，主程式的 keydown 以
 *    e.code === "Space" 判斷，所以媒體鍵從來沒有生效，現已改為
 *    直接呼叫 window.__mpMediaKey（見 src/index.html 尾段）。
 * 6. 持久化修復：單首加入的歌以前只讀標籤不寫庫（見 main.rs 的
 *    upsert_track_cmd）；播放清單 / 設定以前只在記憶體，現由
 *    index.html 在每次改動時即時寫入 SQLite（save_playlists_cmd /
 *    save_setting_cmd），關閉程式時不需再等前端寫入。
 *
 * 若在瀏覽器開啟（無 Tauri），本檔案不做任何事，v18 網頁版照常運作。
 */
(function () {
  'use strict';

  function isTauri() {
    return !!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke);
  }
  function invoke(cmd, args) {
    if (!isTauri()) return Promise.reject(new Error('非 Tauri 環境'));
    return window.__TAURI__.core.invoke(cmd, args || {});
  }
  function assetUrl(path) {
    if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.convertFileSrc) {
      return window.__TAURI__.core.convertFileSrc(path);
    }
    return path;
  }

  // 還原持久化設定：讀取 Rust 儲存的設定，寫回 localStorage 供 v18 前端使用。
  function restoreSettings() {
    invoke('load_settings_cmd').then(function (settings) {
      Object.keys(settings || {}).forEach(function (k) {
        try { localStorage.setItem('mp-setting-' + k, JSON.stringify(settings[k])); } catch (e) {}
      });
      // Discord Client ID：還原後自動嘗試連接（失敗會如實顯示未連接）。
      if (settings && settings['discord.client_id']) {
        invoke('discord_connect_cmd', { clientId: String(settings['discord.client_id']) })
          .catch(function () {});
      }
    }).catch(function () {});
  }

  // 還原音樂庫：讀取索引中的路徑清單，供前端以 asset:// URL 重新載入。
  // 注意：音訊本身仍在使用者原本的資料夾，程式只記路徑，不複製檔案。
  // 重要：舊版只把結果放到 window.__nativeLibrary 就完事，前端 v18
  // 根本沒有讀它，所以重開後歌庫「看似」在資料庫，實際上一首歌
  // 都不會出現在列表；現在 boot() 會再派發 mp-native-ready 事件，
  // 由 index.html 的原生載入器真正把這些歌放進 tracks[]。
  function restoreLibrary() {
    return invoke('load_library_cmd').then(function (tracks) {
      window.__nativeLibrary = (tracks || []).map(function (t) {
        return { path: t.path, folder: t.folder, title: t.title, artist: t.artist,
                 album: t.album, durationSecs: t.duration_secs,
                 sampleRateHz: t.sample_rate_hz, bitDepth: t.bit_depth,
                 bitrateKbps: t.bitrate_kbps, coverPath: t.cover_path, pinnedCover: t.pinned_cover || null, pinnedCoverThumb: t.pinned_cover_thumb || null,
                 lyricsCache: t.lyrics_text || null,
                 lyricsOnline: !!t.lyrics_online,
                 lyricsOffset: (typeof t.lyrics_offset === 'number' ? t.lyrics_offset : null),
                 addedAt: (typeof t.added_at === 'number' ? t.added_at : null),
                 cueStartSecs: (typeof t.cue_start_secs === 'number' ? t.cue_start_secs : null),
                 cueEndSecs: (typeof t.cue_end_secs === 'number' ? t.cue_end_secs : null),
                 cueTrackNo: (typeof t.cue_track_no === 'number' ? t.cue_track_no : null),
                 url: assetUrl(String(t.path).replace(/#cue:\d+$/, '')) };
      });
      return window.__nativeLibrary;
    }).catch(function () { return []; });
  }

  // Discord 活動更新（由前端播放狀態改變時呼叫；背景時 Rust 會節流至 15 秒）。
  function updateDiscord(activity, force, seq) {
    return invoke('discord_set_activity_cmd', { activity: activity, force: !!force, seq: seq || null })
      .catch(function () { return { status: 'discord_not_running' }; });
  }

  window.MusicPlayerNative = {
    isTauri: isTauri,
    invoke: invoke,
    assetUrl: assetUrl,
    restoreSettings: restoreSettings,
    restoreLibrary: restoreLibrary,
    updateDiscord: updateDiscord,
    /* explicit=true 只俾用戶撳「加入整個資料夾」嗰陣用：之前移除
       過嘅歌主動再加要返嚟。背景重掃已知資料夾唔傳（false），
       用戶清除咗嘅歌唔會俾重掃加返。 */
    scanFolder: function (path, explicit) { return invoke('scan_folder_cmd', { path: path, explicit: !!explicit }); },
    listFolders: function () { return invoke('list_folders_cmd'); },
    pickFolder: function () { return invoke('pick_folder_cmd'); },
    pickFiles: function () { return invoke('pick_files_cmd'); },
    trackMeta: function (path) { return invoke('track_meta_cmd', { path: path }); },
    toggleMiniPlayer: function () { return invoke('toggle_mini_player_cmd'); },
    showMainWindow: function () { return invoke('show_main_window_cmd'); },
    upsertTrack: function (path) { return invoke('upsert_track_cmd', { path: path }); },
    addDroppedPaths: function (paths) { return invoke('add_dropped_paths_cmd', { paths: paths }); },
    readLyric: function (path) { return invoke('read_lyric_cmd', { path: path }); },
    // 中央歌詞資料夾：編輯 / 新加 / 匯出先寫檔；上網搵返嚟嘅歌詞唔會行呢度。
    getLyricsDir: function () { return invoke('get_lyrics_dir_cmd'); },
    getCentralLyric: function (songPath, artist) { return invoke('get_central_lyric_cmd', { songPath: songPath, artist: artist || '' }); },
    getEmbeddedLyric: function (songPath) { return invoke('get_embedded_lyric_cmd', { songPath: songPath }); },
    saveCentralLyric: function (songPath, artist, text) { return invoke('save_central_lyric_cmd', { songPath: songPath, artist: artist || '', text: text }); },
    // 在線歌詞快取：只喺用戶開咗「快取在線歌詞」嗰陣先呼叫寫入。
    setOnlineLyricsCache: function (songPath, text) { return invoke('set_online_lyrics_cache_cmd', { songPath: songPath, text: text }); },
    onlineLyricsCacheStats: function () { return invoke('online_lyrics_cache_stats_cmd'); },
    clearOnlineLyricsCache: function () { return invoke('clear_online_lyrics_cache_cmd'); },
    clearOnlineLyricsCacheForSong: function (songPath) { return invoke('clear_online_lyrics_cache_for_song_cmd', { songPath: songPath }); },
    // 逐首歌詞同步偏移（秒，±10）。
    setLyricsOffset: function (songPath, offset) { return invoke('set_lyrics_offset_cmd', { songPath: songPath, offset: offset }); },
    setPinnedCover: function (songPath, coverPath) { return invoke('set_pinned_cover_cmd', { songPath: songPath, coverPath: coverPath }); },
    deleteTrack: function (path) { return invoke('delete_track_cmd', { path: path }); },
    clearLibrary: function () { return invoke('clear_library_cmd'); },
    savePlaylists: function (playlists) { return invoke('save_playlists_cmd', { playlists: playlists }); },
    // 全部歌曲自訂次序（拖單曲 / ui_V2 拖專輯成組搬位後寫入）。
    saveLibraryOrder: function (paths) { return invoke('save_library_order_cmd', { paths: paths }); },
    loadPlaylists: function () { return invoke('load_playlists_cmd'); },
    exportPlaylistsFile: function (content) { return invoke('export_playlists_file_cmd', { content: content }); },
    importPlaylistsFile: function () { return invoke('import_playlists_file_cmd'); },
    saveSetting: function (key, value) { return invoke('save_setting_cmd', { key: key, value: String(value) }); },
    loadSettings: function () { return invoke('load_settings_cmd'); },
    discordConnect: function (clientId) { return invoke('discord_connect_cmd', { clientId: clientId }); },
    discordStatus: function () { return invoke('discord_status_cmd'); },
    discordClear: function (seq) { return invoke('discord_clear_cmd', { seq: seq || null }); },
    discordUploadCover: function (coverPath, base64) { return invoke('discord_upload_cover_cmd', { coverPath: coverPath || null, base64: base64 || null }); },
    // 自訂背景圖：data URL → Rust 複製到 %APPDATA%/Music Player/backgrounds/ 永久儲存。
    saveBackgroundImage: function (dataUrl) { return invoke('save_background_image_cmd', { dataUrl: dataUrl }); },
    savePlaylistCover: function (id, dataUrl) { return invoke('save_playlist_cover_cmd', { playlistId: id, dataUrl: dataUrl }); },
    clearPlaylistCover: function (id) { return invoke('clear_playlist_cover_cmd', { playlistId: id }); },
    saveCustomIcon: function (dataUrl) { return invoke('save_custom_icon_cmd', { dataUrl: dataUrl }); },
    clearBackgroundImage: function () { return invoke('clear_background_image_cmd'); },
    getAppDiag: function () { return invoke('get_app_diag_cmd'); },
    updateSmtc: function (update) { return invoke('update_smtc_cmd', { update: update }); },
    // 安裝完整性檢查（設定 → 診斷「檢查更新」一併跑）+ 開最新版下載頁。
    installIntegrity: function () { return invoke('install_integrity_cmd'); },
    openLatestRelease: function () { return invoke('open_latest_release_cmd'); },
    // 原生版遷移（v1.0.52）：查新版安裝/搬移狀態、下載安裝檔、刪舊版程式。
    nativeMigrationStatus: function () { return invoke('native_migration_status_cmd'); },
    downloadNativeInstaller: function () { return invoke('download_native_installer_cmd'); },
    deleteOldProgram: function () { return invoke('delete_old_program_cmd'); },
    noteHtml5Drop: function (count, firstName) { return invoke('note_html5_drop_cmd', { count: count, firstName: firstName }); },
    // Windows 播放裝置原生列舉（WASAPI）：真名 + 預設標記。
    listAudioDevices: function () { return invoke('list_audio_devices_cmd'); },
    setDefaultAudioDevice: function (deviceId) { return invoke('set_default_audio_device_cmd', { deviceId: deviceId }); },
    probeAudioCodec: function (path) { return invoke('probe_audio_codec_cmd', { path: path }); },
    decodeAudio: function (path) { return invoke('decode_audio_cmd', { path: path }); },
    // 喺檔案總管顯示並選中該檔案（歌曲「…」選單「開啟檔案位置」）。
    revealInExplorer: function (path) { return invoke('reveal_in_explorer_cmd', { path: path }); },
    // refresh 補封面：列出指定 folder 入面一層嘅圖檔（連修改時間）。
    checkFolderCovers: function (folders) { return invoke('check_folder_covers_cmd', { folders: folders }); },
    // 封面修復：驗證 DB 封面檔，爛咗重新抽內嵌封面/清走舊路徑。
    repairCovers: function (items) { return invoke('repair_covers_cmd', { items: items }); },
    clearWebviewCache: function () { return invoke('clear_webview_cache_cmd'); },
    quit: function () { return invoke('quit_app_cmd'); }
  };

  // Tauri 就緒後才還原；若 __TAURI__ 尚未注入，等一會再試。
  function boot() {
    if (!isTauri()) return;
    // 無邊框視窗：顯示自訂標題列（主視窗）。迷你視窗唔可以顯示——
    // v1.0.5 根因：舊版呢度唔分視窗，一律 tb.hidden = false，結果
    // 迷你視窗（得 64px 高）頂部多咗成條 38px 標題列，遮住大半個
    // 迷你橫條，成個迷你播放器睇落壞咗。依家按 window label 判斷，
    // 迷你視窗保持收起標題列。
    try {
      document.body.classList.add('mp-tauri');
      var tb = document.getElementById('titleBar');
      var isMiniWin = false;
      try {
        var w = window.__TAURI__ && window.__TAURI__.window && window.__TAURI__.window.getCurrentWindow && window.__TAURI__.window.getCurrentWindow();
        isMiniWin = !!(w && w.label === 'mini-player');
      } catch (e) {}
      if (tb) tb.hidden = isMiniWin;
    } catch (e) {}
    restoreSettings();
    document.dispatchEvent(new CustomEvent('mp-settings-ready'));
    restoreLibrary().then(function () {
      // 通知 index.html 的原生載入器：原生歌庫已就緒，可以放進 tracks[]。
      // index.html 的主 script 比本檔案早執行，所以不能只靠載入順序。
      if (typeof window.__mpLoadNativeLibrary === 'function') window.__mpLoadNativeLibrary();
      document.dispatchEvent(new CustomEvent('mp-native-ready'));
    }, function () {
      // 音樂庫載入失敗都一樣要派發 mp-native-ready：舊版失敗嗰陣
      // .catch 靜靜吞咗，事件永遠唔嚟，設定還原 / 迷你同步就永遠
      // 唔跑，音量亦永遠唔 save。失敗嗰陣歌庫係空，但設定還原、
      // 拖放監聽、迷你同步都要照跑。
      document.dispatchEvent(new CustomEvent('mp-native-ready'));
    });
    // 後端通知音樂庫資料夾有變更（debounce 後）：提示使用者重新掃描。
    if (window.__TAURI__.event) {
      window.__TAURI__.event.listen('library-changed', function () {
        document.dispatchEvent(new CustomEvent('mp-library-changed'));
      });
    }
  }
  if (isTauri()) boot();
  else {
    var tries = 0;
    var timer = setInterval(function () {
      tries++;
      if (isTauri() || tries > 20) { clearInterval(timer); if (isTauri()) boot(); }
    }, 250);
  }
})();
