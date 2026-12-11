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
 * 4. 沒有每秒輪詢：前景時資源讀數每 1 秒由 Rust 主動推送
 *    （resource-usage 事件）；背景時改為每 5 秒推送一次。
 * 5. 封面縮圖快取有上限（200 MB）與「清除快取」按鈕，只刪縮圖，不刪歌。
 */
(function () {
  'use strict';

  var DEFAULTS = {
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
        powerSaving: 'power_saving',
        spectrumInBackground: 'spectrum_in_background',
        lowUpdateInBackground: 'low_update_in_background',
        pauseAnimationsWhenIdle: 'pause_animations_when_idle'
      })[k], value: String(state[k]) }).catch(function () {});
    });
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
      // 全域媒體鍵（Rust 以 tauri-plugin-global-shortcut 系統級註冊，
      // 背景 / 最小化時一樣收到）→ 直接呼叫主程式的媒體鍵入口。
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
        applyBackgroundClass();
        restartResourceTimer();
      }
      __perfRestored = true;
    }).catch(function () {});
  }
  ensureTauriListeners();
  document.addEventListener('mp-native-ready', ensureTauriListeners);

  // 資源讀數：前景 1 秒、背景 5 秒；背景時不主動輪詢，等 Rust 推送。
  function restartResourceTimer() {
    if (resourceTimer) { clearInterval(resourceTimer); resourceTimer = null; }
    if (!state.powerSaving) return;
    var interval = isBackground ? 5000 : 1000;
    resourceTimer = setInterval(function () {
      if (isBackground) return; // 背景時只等 Rust 每 5 秒推送，不主動問。
      tauriInvoke('get_resource_usage_cmd').then(function (u) {
        lastResource = u; updateReadout();
      }).catch(function () {});
    }, interval);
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
  function buildPane() {
    var pane = document.createElement('div');
    pane.id = 'mp-perf-pane';
    pane.className = 'mp-perf-pane';
    pane.innerHTML =
      '<h3>效能</h3>' +
      '<p class="mp-perf-note">背景省電模式：視窗最小化、隱藏或縮到系統匣時，自動停止頻譜與動畫、降低更新頻率，減少 CPU 與記憶體佔用。</p>' +
      '<div id="mp-perf-readout" class="mp-perf-readout">讀取中…</div>' +
      '<label class="mp-perf-row"><input type="checkbox" id="mp-perf-power"><span class="mp-perf-row-text"><span class="mp-perf-row-title">省電 / 背景模式</span><span class="mp-perf-row-desc">視窗最小化或隱藏時，自動進入省電模式，減少 CPU 與記憶體佔用。</span></span></label>' +
      '<label class="mp-perf-row"><input type="checkbox" id="mp-perf-spectrum"><span class="mp-perf-row-text"><span class="mp-perf-row-title">後台時停用頻譜</span><span class="mp-perf-row-desc">程式在背景時停止繪畫頻譜，播歌不受影響。</span></span></label>' +
      '<label class="mp-perf-row"><input type="checkbox" id="mp-perf-lowupdate"><span class="mp-perf-row-text"><span class="mp-perf-row-title">後台時降低更新頻率</span><span class="mp-perf-row-desc">背景時歌詞與進度改為每 1 秒更新一次。</span></span></label>' +
      '<label class="mp-perf-row"><input type="checkbox" id="mp-perf-pauseanim"><span class="mp-perf-row-text"><span class="mp-perf-row-title">閒置時暫停動畫</span><span class="mp-perf-row-desc">視窗閒置時暫停背景動畫，回到前景即恢復。</span></span></label>' +
      '<div class="mp-perf-row"><span class="mp-perf-row-text"><span class="mp-perf-row-title">封面縮圖快取</span><span class="mp-perf-row-desc" id="mp-perf-cache">計算中…</span></span> ' +
      '<button id="mp-perf-clear-cache" type="button">清除快取</button></div>' +
      '<p class="mp-perf-note">快取上限 200 MB，只刪除縮圖，不會刪除歌曲或音樂庫索引。</p>';
    pane.querySelector('#mp-perf-power').checked = state.powerSaving;
    pane.querySelector('#mp-perf-spectrum').checked = !state.spectrumInBackground;
    pane.querySelector('#mp-perf-lowupdate').checked = state.lowUpdateInBackground;
    pane.querySelector('#mp-perf-pauseanim').checked = state.pauseAnimationsWhenIdle;
    pane.querySelector('#mp-perf-power').addEventListener('change', function (e) {
      state.powerSaving = e.target.checked; save(); applyBackgroundClass(); restartResourceTimer();
    });
    pane.querySelector('#mp-perf-spectrum').addEventListener('change', function (e) {
      state.spectrumInBackground = !e.target.checked; save();
      setBackground(isBackground); // 立即重新評估頻譜是否可畫
    });
    pane.querySelector('#mp-perf-lowupdate').addEventListener('change', function (e) {
      state.lowUpdateInBackground = e.target.checked; save();
    });
    pane.querySelector('#mp-perf-pauseanim').addEventListener('change', function (e) {
      state.pauseAnimationsWhenIdle = e.target.checked; save(); applyBackgroundClass();
    });
    pane.querySelector('#mp-perf-clear-cache').addEventListener('click', function () {
      tauriInvoke('clear_cover_cache_cmd').then(function (freed) {
        var mb = Math.round(freed / 1024 / 1024 * 10) / 10;
        document.getElementById('mp-perf-cache').textContent = '封面縮圖快取：已清除 ' + mb + ' MB';
      }).catch(function () {});
    });
    tauriInvoke('cache_size_cmd').then(function (bytes) {
      var el = document.getElementById('mp-perf-cache');
      if (el) el.textContent = '封面縮圖快取：' + fmtMB(bytes / 1024 / 1024) + ' / 上限 200 MB';
    }).catch(function () {});
    return pane;
  }

  // 嘗試注入設定對話框的導覽列；若結構不符，改為獨立面板（Ctrl+Shift+P 開啟）。
  function tryInjectIntoSettings() {
    var navs = document.querySelectorAll('[class*="setting"] button, [id*="setting"] button, nav button');
    for (var i = 0; i < navs.length; i++) {
      var b = navs[i];
      if (/說明|Discord/.test(b.textContent || '') && b.parentElement) {
        var item = document.createElement('button');
        item.type = 'button';
        item.textContent = '效能';
        item.className = b.className;
        item.addEventListener('click', openPerfPanel);
        b.parentElement.appendChild(item);
        return true;
      }
    }
    return false;
  }

  function openPerfPanel() {
    var old = document.getElementById('mp-perf-modal');
    if (old) { old.remove(); return; }
    var modal = document.createElement('div');
    modal.id = 'mp-perf-modal';
    modal.className = 'mp-perf-modal';
    modal.appendChild(buildPane());
    var close = document.createElement('button');
    close.type = 'button'; close.textContent = '關閉'; close.className = 'mp-perf-close';
    close.addEventListener('click', function () { modal.remove(); });
    modal.appendChild(close);
    document.body.appendChild(modal);
    updateReadout();
  }

  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey && e.shiftKey && (e.key === 'P' || e.key === 'p')) openPerfPanel();
  });

  // 設定對話框是動態開啟的，用 MutationObserver 等它出現再注入。
  var injected = false;
  var obs = new MutationObserver(function () {
    if (!injected && tryInjectIntoSettings()) { injected = true; obs.disconnect(); }
  });
  obs.observe(document.documentElement, { childList: true, subtree: true });

  // 背景省電 CSS：暫停動畫、停止背景漂移與封面旋轉。
  var style = document.createElement('style');
  style.textContent =
    '.mp-bg-saver .np-bg, .mp-bg-saver [class*="bg-drift"], .mp-bg-saver [class*="animated-bg"] { animation-play-state: paused !important; }' +
    '.mp-pause-anim * { animation-play-state: paused !important; }' +
    '.mp-perf-modal { position: fixed; inset: 0; margin: auto; width: min(560px, 92vw); height: fit-content; max-height: 86vh; overflow: auto; z-index: 9999; background: var(--surface, #171129); color: var(--text, #fff); border: 1px solid var(--border, #333); border-radius: 16px; padding: 20px; box-shadow: 0 20px 60px rgba(0,0,0,.5); }' +
    '.mp-perf-row { display: flex; align-items: flex-start; gap: 8px; margin: 12px 0; }' +
    '.mp-perf-row input[type="checkbox"] { margin-top: 3px; flex: 0 0 auto; }' +
    '.mp-perf-row-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }' +
    '.mp-perf-row-title { font-weight: 700; font-size: 14px; }' +
    '.mp-perf-row-desc { opacity: .7; font-size: 13px; }' +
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

  applyBackgroundClass();
  restartResourceTimer();
})();
