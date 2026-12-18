/* performance.js — 「設定 > 效能」與背景省電模式（Windows 版新增，v18 沒有）
 *
 * 書面語介面。核心做法：
 * 1. 前景時一切正常；視窗最小化 / 隱藏 / 失去焦點 / 縮到系統匣時，
 *    立即進入背景模式：html 加上 .mp-bg-saver，暫停背景漂移、封面旋轉、
 *    脈動等 CSS 動畫；通知 Rust 後端（set_background_mode），後端隨即
 *    將 Discord 更新節流至最多每 15 秒一次、只保留一個 5 秒低頻計時器。
 * 2. 頻譜：背景時預設完全停止繪畫。v17 的頻譜本來只在全屏封面頁開住、
 *    播放中、可見時才畫（~30fps、40 柱）；本檔案再加一道閘——背景時
 *    若未開啟「後台時停用頻譜」以外的例外，一律不畫，恢復前景才繼續。
 *    暫停時 AudioContext 掛起，不佔用音訊執行緒（由前端播放邏輯在
 *    pause 時呼叫 window.__perf.suspendAudio()，見下方）。
 * 3. 歌詞同步 / 進度更新：背景時降頻至 1 秒一次（由 Rust
 *    get_update_interval_cmd 回傳的間隔為準）；沒有歌詞頁可見時不更新。
 * 4. 資源讀數淨喺「設定 → 效能」頁可見嗰陣每秒問 Rust 一次，
 *    設定冇開完全唔輪詢（v1.0.22 起 Rust 唔再主動推送）。
 * 5. 封面縮圖快取有上限（200 MB）與「清除快取」按鈕，只刪縮圖，不刪歌。
 */
(function () {
  'use strict';

  var DEFAULTS = {
    disableGpuEffects: false,     // 關閉 GPU 效果（預設關，效果照常）
    visualizer60fps: false,       // 視覺效果 60fps（預設關，30fps 封頂）
    powerSaving: true,            // 省電 / 背景模式
    spectrumInBackground: false,  // 後台時停用頻譜（預設停用）
    lowUpdateInBackground: true,  // 後台時降低更新頻率
    pauseAnimationsWhenIdle: true // 閒置時暫停動畫
  };

  var state = Object.assign({}, DEFAULTS);
  try {
    var saved = JSON.parse(localStorage.getItem('mp-perf-settings') || '{}');
    state = Object.assign({}, DEFAULTS, saved);
  } catch (e) { /* 讀不到就用預設 */ }

  var isBackground = false;
  var resourceTimer = null;
  var lastResource = null;

  function tauriInvoke(cmd, args) {
    if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
      return window.__TAURI__.core.invoke(cmd, args || {});
    }
    return Promise.reject(new Error('Tauri 未就緒'));
  }

  function save() {
    try { localStorage.setItem('mp-perf-settings', JSON.stringify(state)); } catch (e) {}
    // 同步到 Rust 後端持久化（%APPDATA%/Music Player/library.db），重開後保留。
    Object.keys(state).forEach(function (k) {
      tauriInvoke('save_setting_cmd', { key: 'perf.' + ({
        disableGpuEffects: 'disable_gpu_effects',
        visualizer60fps: 'visualizer_60fps',
        powerSaving: 'power_saving',
        spectrumInBackground: 'spectrum_in_background',
        lowUpdateInBackground: 'low_update_in_background',
        pauseAnimationsWhenIdle: 'pause_animations_when_idle'
      })[k], value: String(state[k]) }).catch(function () {});
    });
  }

  // 「關閉 GPU 效果」：html.mp-no-gpu 由 index.html CSS 卸走
  // backdrop blur / 全屏即時模糊 / 歌詞光暈 / 動畫過渡；
  // 頻譜經 __perfNoGpuEffects 旗標停畫（vizWanted 把關）。
  function applyGpuClass() {
    document.documentElement.classList.toggle('mp-no-gpu', !!state.disableGpuEffects);
    window.__perfNoGpuEffects = !!state.disableGpuEffects;
  }

  // 視覺效果幀率上限：主程式 butterFrame 每幀讀呢個旗標，
  // 開關即時生效，唔使重開；「關閉 GPU 效果」開啟時視覺
  // 效果照樣停用，呢個開關唔會繞過嗰道把關。
  function applyVisualizerFps() {
    window.__perfVisualizer60fps = !!state.visualizer60fps;
    document.dispatchEvent(new CustomEvent('mp-visualizer-fps-change'));
  }

  function applyBackgroundClass() {
    document.documentElement.classList.toggle('mp-bg-saver', isBackground && state.powerSaving);
    document.documentElement.classList.toggle('mp-pause-anim', isBackground && state.pauseAnimationsWhenIdle);
  }

  function setBackground(bg) {
    if (isBackground === bg) return;
    isBackground = bg;
    applyBackgroundClass();
    tauriInvoke('set_background_mode_cmd', { background: bg }).catch(function () {});
    // 背景時：停止頻譜繪畫（除非使用者明確允許後台頻譜）。
    if (bg && !state.spectrumInBackground) {
      window.__perfSpectrumAllowed = false;
      var ev = new CustomEvent('mp-spectrum-stop');
      document.dispatchEvent(ev);
    } else {
      window.__perfSpectrumAllowed = true;
      document.dispatchEvent(new CustomEvent('mp-spectrum-resume'));
    }
    restartResourceTimer();
    updateReadout();
  }

  // 暫停時掛起 AudioContext（前端播放器在 pause 時呼叫此函數）。
  window.__perfSuspendAudio = function (ctx) {
    if (ctx && ctx.state === 'running') { ctx.suspend().catch(function () {}); }
  };
  window.__perfResumeAudio = function (ctx) {
    if (ctx && ctx.state === 'suspended') { ctx.resume().catch(function () {}); }
  };

  // 背景偵測：分頁隱藏、視窗失去焦點、Tauri 後端事件三路。
  document.addEventListener('visibilitychange', function () {
    setBackground(document.hidden);
  });
  window.addEventListener('blur', function () { setBackground(true); });
  window.addEventListener('focus', function () { setBackground(false); });

  function listenTauriEvents() {
    if (!window.__TAURI__ || !window.__TAURI__.event) return;
    window.__TAURI__.event.listen('app-background', function (e) { setBackground(!!e.payload); });
    window.__TAURI__.event.listen('resource-usage', function (e) {
      lastResource = e.payload;
      updateReadout();
    });
    window.__TAURI__.event.listen('media-key', function (e) {
      // SMTC 媒體鍵（v1.0.21 起 Windows 按目前播放工作階段分派，
      // Rust 收到系統按鈕事件後轉發）→ 直接呼叫主程式的媒體鍵入口。
      // 舊版轉發合成 KeyboardEvent 只填 key 不填 code，主程式的
      // keydown 以 e.code === "Space" 判斷，所以播放/暫停從來沒有
      // 生效，下一首 / 上一首亦沒有對應的 key 處理；現已改為直接呼叫。
      if (typeof window.__mpMediaKey === 'function') {
        window.__mpMediaKey(e.payload);
      } else {
        // 主程式尚未就緒：等一會再試一次（只試一次，避免重複觸發）。
        setTimeout(function () {
          if (typeof window.__mpMediaKey === 'function') window.__mpMediaKey(e.payload);
        }, 300);
      }
    });
  }
  // Tauri 事件監聽：重試式註冊。舊版只試一次——若 performance.js
  // 載入嗰陣 window.__TAURI__ 仲未注入，佢就去等一個從來冇人派發
  // 的 'tauri-ready' 事件，結果全域媒體鍵 / 資源讀數監聽器永遠
  // 註冊唔到（同迷你播放器、拖放、標題列一樣的注入時序 bug）。
  var __perfListenersDone = false, __perfListenerTries = 0;
  function ensureTauriListeners() {
    if (__perfListenersDone) return;
    if (!window.__TAURI__ || !window.__TAURI__.event) {
      if (++__perfListenerTries <= 20) setTimeout(ensureTauriListeners, 500);
      return;
    }
    listenTauriEvents();
    __perfListenersDone = true;
    restorePerfFromRust();
  }
  // 效能設定由 Rust 還原：save() 會寫 localStorage + Rust perf.*，
  // 但載入只讀 localStorage——WebView2 嘅 localStorage 一旦清走，
  // 設定就唔見。Rust 嗰邊有值就以 Rust 為準，再寫返 localStorage。
  var __perfRestored = false;
  function restorePerfFromRust() {
    if (__perfRestored) return;
    tauriInvoke('load_settings_cmd').then(function (settings) {
      if (!settings) return;
      var map = {
        'perf.disable_gpu_effects': 'disableGpuEffects',
        'perf.visualizer_60fps': 'visualizer60fps',
        'perf.power_saving': 'powerSaving',
        'perf.spectrum_in_background': 'spectrumInBackground',
        'perf.low_update_in_background': 'lowUpdateInBackground',
        'perf.pause_animations_when_idle': 'pauseAnimationsWhenIdle'
      };
      var changed = false;
      Object.keys(map).forEach(function (k) {
        if (settings[k] != null) {
          state[map[k]] = String(settings[k]) === 'true';
          changed = true;
        }
      });
      if (changed) {
        try { localStorage.setItem('mp-perf-settings', JSON.stringify(state)); } catch (e) {}
        applyGpuClass();
        applyVisualizerFps();
        applyBackgroundClass();
        restartResourceTimer();
        syncPerfSwitches();
      }
      __perfRestored = true;
    }).catch(function () {});
  }
  ensureTauriListeners();
  document.addEventListener('mp-native-ready', ensureTauriListeners);

  // 資源讀數（v1.0.22 效能 1）：淨喺「設定 → 效能」頁可見
  // 嗰陣每秒問 Rust 一次；設定冇開 / 唔喺效能頁就完全唔行
  // 計時器，唔 invoke。Rust 嗰邊亦唔再每 5 秒主動刷新推送，
  // 兩邊唔再重複。背景模式一樣照問（讀數就係俾人睇背景
  // 省唔省電），但淨限效能頁開住嗰陣。
  function perfPaneVisible() {
    var modal = document.getElementById('settingsModal');
    if (!modal || modal.hidden) return false;
    var pane = document.getElementById('pane-perf');
    return !!pane && (pane.classList.contains('active') || pane.classList.contains('searching'));
  }
  function restartResourceTimer() {
    if (resourceTimer) { clearInterval(resourceTimer); resourceTimer = null; }
    if (!perfPaneVisible()) return;
    var tick = function () {
      if (!perfPaneVisible()) { restartResourceTimer(); return; }
      tauriInvoke('get_resource_usage_cmd').then(function (u) {
        lastResource = u; updateReadout();
      }).catch(function () {});
    };
    tick();
    resourceTimer = setInterval(tick, 1000);
  }
  // 設定開關 / 切頁 / 搜尋令效能頁可見度變嗰陣，開停計時器。
  // 用 MutationObserver 睇 modal hidden 同 pane class，
  // 唔使喺 index.html 每個入口逐個加 hook。
  function watchPerfVisibility() {
    var modal = document.getElementById('settingsModal');
    var pane = document.getElementById('pane-perf');
    if (!modal || !pane || typeof MutationObserver === 'undefined') return;
    var obs = new MutationObserver(function () { restartResourceTimer(); });
    obs.observe(modal, { attributes: true, attributeFilter: ['hidden'] });
    obs.observe(pane, { attributes: true, attributeFilter: ['class'] });
  }

  function fmtMB(mb) { return (Math.round(mb * 10) / 10) + ' MB'; }

  function updateReadout() {
    var el = document.getElementById('mp-perf-readout');
    if (!el) return;
    if (!lastResource) { el.textContent = '讀取中…'; return; }
    el.textContent = '模式：' + (lastResource.mode === 'background' ? '背景（省電）' : '前景')
      + '　CPU：' + (Math.round(lastResource.cpu_percent * 10) / 10) + '%'
      + '　記憶體：' + fmtMB(lastResource.memory_mb)
      + '　活躍計時器：' + lastResource.active_timers + ' 個';
  }

  // ---- 「設定 > 效能」頁面 ----
  // v1.0.6：效能頁改做正式設定頁（index.html 入面 data-spane="perf"
  // 嘅 nav + #pane-perf），唔再靠脆弱嘅文字搜尋注入開獨立彈窗——
  // 舊版 tryInjectIntoSettings 搵唔到啱嘅掣嗰陣成頁就唔見咗，
  // 用戶見到嘅效能頁得返解說、冇開關撳。呢度只負責綁定正式頁
  // 入面嘅開關（.switch，aria-checked）、資源讀數同快取行；
  // 開關狀態經 save() 存入 SQLite perf.* + localStorage，重開記得。
  var PERF_SWITCHES = [
    { id: 'mp-perf-nogpu',     key: 'disableGpuEffects',     invert: false },
    { id: 'mp-perf-viz60',     key: 'visualizer60fps',       invert: false },
    { id: 'mp-perf-power',     key: 'powerSaving',           invert: false },
    { id: 'mp-perf-spectrum',  key: 'spectrumInBackground',  invert: true },
    { id: 'mp-perf-lowupdate', key: 'lowUpdateInBackground', invert: false },
    { id: 'mp-perf-pauseanim', key: 'pauseAnimationsWhenIdle', invert: false }
  ];
  function syncPerfSwitches() {
    PERF_SWITCHES.forEach(function (cfg) {
      var el = document.getElementById(cfg.id);
      if (!el) return;
      var on = cfg.invert ? !state[cfg.key] : !!state[cfg.key];
      el.setAttribute('aria-checked', on ? 'true' : 'false');
    });
  }
  function refreshDecodeCacheSize(prefix) {
    tauriInvoke('decode_cache_size_cmd').then(function (stats) {
      var el = document.getElementById('mp-perf-decode-cache');
      if (el) el.textContent = (prefix || '') + '解碼快取：' + fmtMB((stats.bytes || 0) / 1024 / 1024) + ' / 上限 512 MB（' + (stats.files || 0) + ' 個檔案，超過自動清除最舊，播放中的檔案保留）';
    }).catch(function () {});
  }
  function refreshCacheSize() {
    tauriInvoke('cache_size_cmd').then(function (bytes) {
      var el = document.getElementById('mp-perf-cache');
      if (el) el.textContent = '封面縮圖快取：' + fmtMB(bytes / 1024 / 1024) + ' / 上限 200 MB';
    }).catch(function () {});
  }
  var __perfPaneBound = false;
  function bindPerfPane() {
    if (__perfPaneBound) { syncPerfSwitches(); return; }
    if (!document.getElementById('pane-perf')) return;
    __perfPaneBound = true;
    PERF_SWITCHES.forEach(function (cfg) {
      var el = document.getElementById(cfg.id);
      if (!el) return;
      el.addEventListener('click', function () {
        var now = el.getAttribute('aria-checked') !== 'true';
        el.setAttribute('aria-checked', now ? 'true' : 'false');
        state[cfg.key] = cfg.invert ? !now : now;
        save();
        applyGpuClass();
        if (cfg.key === 'visualizer60fps') applyVisualizerFps();
        applyBackgroundClass();
        if (cfg.key === 'disableGpuEffects') {
          // 即時生效：開咗即停頻譜繪畫；閂返通知主程式，
          // 下一次切頁 / 播放狀態變化時 vizWanted 會重新放行。
          document.dispatchEvent(new CustomEvent(state.disableGpuEffects ? 'mp-spectrum-stop' : 'mp-spectrum-resume'));
          if (!state.disableGpuEffects) {
            document.dispatchEvent(new Event('visibilitychange'));
          }
        }
        restartResourceTimer();
        if (cfg.key === 'spectrumInBackground') {
          // 立即重新評估頻譜是否可畫（唔經 setBackground，避免
          // isBackground 未變嗰陣俾佢嘅 early-return 擋走）。
          if (isBackground && !state.spectrumInBackground) {
            window.__perfSpectrumAllowed = false;
            document.dispatchEvent(new CustomEvent('mp-spectrum-stop'));
          } else {
            window.__perfSpectrumAllowed = true;
            document.dispatchEvent(new CustomEvent('mp-spectrum-resume'));
          }
        }
      });
    });
    var clearDecodeBtn = document.getElementById('mp-perf-clear-decode-cache');
    if (clearDecodeBtn) clearDecodeBtn.addEventListener('click', function () {
      var keep = window.__mpDecodeCacheInUse || null;
      tauriInvoke('clear_decode_cache_cmd', { keepPath: keep }).then(function (res) {
        if (window.__mpClearDecodeCacheRefs) window.__mpClearDecodeCacheRefs(keep);
        var mb = Math.round((res.freed_bytes || 0) / 1024 / 1024 * 10) / 10;
        var prefix = '已清除 ' + mb + ' MB（' + (res.removed || 0) + ' 個檔案）' +
          (res.skipped ? '，使用中的檔案已保留' : '') + '；';
        refreshDecodeCacheSize(prefix);
      }).catch(function () {});
    });
    var clearBtn = document.getElementById('mp-perf-clear-cache');
    if (clearBtn) clearBtn.addEventListener('click', function () {
      tauriInvoke('clear_cover_cache_cmd').then(function (freed) {
        var mb = Math.round(freed / 1024 / 1024 * 10) / 10;
        var el = document.getElementById('mp-perf-cache');
        if (el) el.textContent = '封面縮圖快取：已清除 ' + mb + ' MB';
      }).catch(function () {});
    });
    // 入效能頁嗰陣刷新讀數同快取大小。
    var nav = document.querySelector('.set-nav-item[data-spane="perf"]');
    if (nav) nav.addEventListener('click', function () { syncPerfSwitches(); updateReadout(); refreshCacheSize(); refreshDecodeCacheSize(); });
    syncPerfSwitches();
    updateReadout();
    refreshCacheSize();
    refreshDecodeCacheSize();
    watchPerfVisibility();
    restartResourceTimer();
  }
  // index.html 主 script 先行、performance.js 後行，正式頁 DOM
  // 應該已經喺度；保險起見 DOMContentLoaded / mp-native-ready 再綁一次。
  applyVisualizerFps();
  bindPerfPane();
  document.addEventListener('DOMContentLoaded', bindPerfPane);
  document.addEventListener('mp-native-ready', bindPerfPane);

  function openPerfPanel() {
    var btn = document.getElementById('btnSettings');
    if (btn) btn.click();
    var nav = document.querySelector('.set-nav-item[data-spane="perf"]');
    if (nav) nav.click();
  }

  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey && e.shiftKey && (e.key === 'P' || e.key === 'p')) openPerfPanel();
  });

  // 背景省電 CSS：暫停動畫、停止背景漂移與封面旋轉。
  var style = document.createElement('style');
  style.textContent =
    '.mp-bg-saver .np-bg, .mp-bg-saver [class*="bg-drift"], .mp-bg-saver [class*="animated-bg"] { animation-play-state: paused !important; }' +
    '.mp-pause-anim * { animation-play-state: paused !important; }' +
    '.mp-perf-readout { font-variant-numeric: tabular-nums; opacity: .85; margin: 8px 0; }' +
    '.mp-perf-note { opacity: .7; font-size: 13px; }';
  document.head.appendChild(style);

  window.__perf = {
    state: state,
    isBackground: function () { return isBackground; },
    setBackground: setBackground,
    openPanel: openPerfPanel,
    updateIntervalMs: function () { return (isBackground && state.lowUpdateInBackground) ? 1000 : 100; }
  };

  // 迷你播放器等其他視窗：主視窗改開關經 localStorage 同步過嚟，
  // 即時跟住切換，唔使重開嗰個視窗。
  window.addEventListener('storage', function (e) {
    if (e.key !== 'mp-perf-settings' || !e.newValue) return;
    try {
      var incoming = JSON.parse(e.newValue);
      if (typeof incoming.disableGpuEffects === 'boolean') {
        state.disableGpuEffects = incoming.disableGpuEffects;
        applyGpuClass();
        syncPerfSwitches();
      }
    } catch (err) {}
  });

  applyGpuClass();
  applyBackgroundClass();
  restartResourceTimer();
})();
