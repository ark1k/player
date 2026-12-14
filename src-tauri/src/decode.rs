//! 原生解碼後備（Windows 版）：Chromium / WebView2 解唔到嘅 M4A
//! （最常見係 ALAC 無損，亦有 HE-AAC / xHE-AAC / Opus 入 MP4 容器、
//! AAC-LD/ELD 等 profile）喺媒體元素會直接失敗：
//! audio.error code=4、DEMUXER_ERROR_NO_SUPPORTED_STREAMS，就算
//! canPlayType 話 AAC(mp4a.40.2)="probably" 都一樣——嗰個只係話
//! AAC-LC 支援，唔代表檔案入面嗰條串流係 AAC-LC。
//!
//! 呢個模組做兩件事：
//! 1. `probe_mp4_codec`：直接 parse MP4 box（stsd entry + esds），
//!    講得出檔案實際係咩 codec，寫入播放診斷，唔使再估係咪 ALAC。
//! 2. `decode_to_wav`：用 Symphonia（純 Rust，支援 AAC-LC / ALAC /
//!    FLAC / MP3 / Vorbis）原生解碼成 24-bit PCM WAV 快取檔，前端
//!    再經 asset 協定播返。Seek / 時長 / EQ graph 全部照舊，因為
//!    播嘅仍然係同一個 <audio> 元素，只係來源換咗做 WAV。
//!
//! 快取：%APPDATA%/Music Player/decode-cache/，以路徑 + 大小 +
//! 修改時間做 key；同一首歌第二次播直接用快取，唔使再解碼。
//! 原檔絕不修改（參考式音樂庫原則不變）。

use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug)]
pub struct CodecInfo {
    /// 人類可讀 codec 名，例如 "ALAC"、"AAC-LC"、"HE-AAC"、"Opus"。
    pub codec: String,
    /// 細節，例如 stsd entry / esds object type / AudioSpecificConfig。
    pub detail: String,
    /// Chromium 媒體元素預期播唔播到（false 就直接行原生解碼，
    /// 唔使等佢失敗一次先至後備）。
    pub chromium_supported: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct DecodeResult {
    pub path: String,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub duration_secs: f64,
    pub cached: bool,
}

// ---------- MP4 box 解析（codec 偵測） ----------

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// 喺一段 box 資料入面搵指定 type 嘅子 box，回傳 (內容起點, 內容長度)。
/// 只掃一層；容器 box（moov/trak/mdia/minf/stbl）由呼叫者逐層入。
fn find_box(data: &[u8], want: &[u8; 4]) -> Option<(usize, usize)> {
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let size32 = read_u32(data, off)? as usize;
        let typ = &data[off + 4..off + 8];
        let (header, size) = if size32 == 1 {
            // 64-bit largesize
            let hi = read_u32(data, off + 8)? as u64;
            let lo = read_u32(data, off + 12)? as u64;
            (16usize, ((hi << 32) | lo) as usize)
        } else if size32 == 0 {
            (8usize, data.len() - off)
        } else {
            (8usize, size32)
        };
        // checked：特製 largesize 接近 usize::MAX 嗰陣 off+size
        // 會 wrap，之後 off 跳返細 offset 形成無限迴圈。
        match off.checked_add(size) {
            Some(end) if size >= header && end <= data.len() + 8 => {}
            _ => break,
        }
        let body_len = size.saturating_sub(header).min(data.len() - off - header);
        if typ == want {
            return Some((off + header, body_len));
        }
        if size == 0 {
            break;
        }
        off += size;
    }
    None
}

/// esds 入面嘅 descriptor 長度係 variable-length（7-bit 一組，最高位續）。
fn read_descriptor_len(data: &[u8], off: &mut usize) -> Option<usize> {
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *data.get(*off)?;
        *off += 1;
        len = (len << 7) | (b & 0x7F) as usize;
        if b & 0x80 == 0 {
            break;
        }
    }
    Some(len)
}

/// 由 esds 內容抽 objectTypeIndication 同 AudioSpecificConfig 嘅
/// audioObjectType（頭 5 bit）。搵唔到就回 (None, None)。
fn parse_esds(data: &[u8]) -> (Option<u8>, Option<u8>) {
    // esds 係 FullBox：頭 4 byte version/flags，之後先係 descriptor。
    let mut off = 4usize;
    let mut oti = None;
    let mut aot = None;
    // ES_Descriptor (0x03)
    if data.get(off) != Some(&0x03) {
        return (None, None);
    }
    off += 1;
    if read_descriptor_len(data, &mut off).is_none() {
        return (None, None);
    }
    // ES_ID (2) + flags (1)；flags 有 optional 欄位要跟住跳。
    let flags = match data.get(off + 2) {
        Some(f) => *f,
        None => return (None, None),
    };
    off += 3;
    if flags & 0x80 != 0 {
        off += 2; // streamDependence
    }
    if flags & 0x40 != 0 {
        // URL_Flag：1 byte 長度 + URL
        if let Some(&l) = data.get(off) {
            off += 1 + l as usize;
        }
    }
    if flags & 0x20 != 0 {
        off += 2; // OCRstream
    }
    // DecoderConfigDescriptor (0x04)
    if data.get(off) != Some(&0x04) {
        return (None, None);
    }
    off += 1;
    if read_descriptor_len(data, &mut off).is_none() {
        return (None, None);
    }
    // objectTypeIndication (1) + streamType (1) + bufferSizeDB (3)
    // + maxBitrate (4) + avgBitrate (4)
    oti = data.get(off).copied();
    off += 13;
    // DecSpecificInfo (0x05)：AudioSpecificConfig
    if data.get(off) == Some(&0x05) {
        off += 1;
        if read_descriptor_len(data, &mut off).is_some() {
            if let Some(&b) = data.get(off) {
                aot = Some(b >> 3);
            }
        }
    }
    (oti, aot)
}

fn aac_profile_name(aot: Option<u8>, oti: Option<u8>) -> (String, bool) {
    match aot {
        Some(1) => ("AAC Main".into(), true),
        Some(2) => ("AAC-LC".into(), true),
        Some(3) => ("AAC SSR".into(), false),
        Some(4) => ("AAC LTP".into(), false),
        Some(5) => ("HE-AAC (SBR)".into(), false),
        Some(6) => ("AAC Scalable".into(), false),
        Some(17) => ("ER AAC-LC".into(), false),
        Some(19) => ("ER AAC LTP".into(), false),
        Some(23) => ("ER AAC-LD".into(), false),
        Some(29) => ("HE-AACv2 (PS)".into(), false),
        Some(39) => ("ER AAC-ELD".into(), false),
        Some(42) => ("xHE-AAC (USAC)".into(), false),
        Some(other) => (format!("AAC (audioObjectType {})", other), false),
        None => match oti {
            Some(0x40) => ("AAC (MPEG-4 Audio)".into(), true),
            Some(0x66) => ("AAC Main".into(), true),
            Some(0x67) => ("AAC-LC".into(), true),
            Some(0x68) => ("AAC SSR".into(), false),
            Some(0x69) | Some(0x6B) => ("MP3 (in MP4)".into(), true),
            _ => ("AAC".into(), true),
        },
    }
}

/// 由 MP4 檔案頭部資料（moov 通常喺頭或者尾，呼叫者俾晒成個
/// moov 搵到嘅範圍）偵測音訊 codec。純函數，方便單元測試。
pub fn probe_mp4_codec_bytes(data: &[u8]) -> Option<CodecInfo> {
    let (moov_off, moov_len) = find_box(data, b"moov")?;
    let moov = &data[moov_off..moov_off + moov_len];
    // 可能有多條 trak；逐條搵有 stsd 嘅。
    let mut rest = moov;
    loop {
        let (trak_off, trak_len) = find_box(rest, b"trak")?;
        let trak = &rest[trak_off..trak_off + trak_len];
        if let Some(info) = probe_trak(trak) {
            return Some(info);
        }
        let next = trak_off + trak_len;
        if next >= rest.len() {
            return None;
        }
        rest = &rest[next..];
    }
}

fn probe_trak(trak: &[u8]) -> Option<CodecInfo> {
    let (mdia_off, mdia_len) = find_box(trak, b"mdia")?;
    let mdia = &trak[mdia_off..mdia_off + mdia_len];
    let (minf_off, minf_len) = find_box(mdia, b"minf")?;
    let minf = &mdia[minf_off..minf_off + minf_len];
    let (stbl_off, stbl_len) = find_box(minf, b"stbl")?;
    let stbl = &minf[stbl_off..stbl_off + stbl_len];
    let (stsd_off, stsd_len) = find_box(stbl, b"stsd")?;
    let stsd = &stbl[stsd_off..stsd_off + stsd_len];
    // stsd: version/flags (4) + entry_count (4)，之後第一個 entry box。
    if stsd.len() < 16 {
        return None;
    }
    let entry_size = read_u32(stsd, 8)? as usize;
    let entry_type = stsd.get(12..16)?;
    let entry_end = (8 + entry_size).min(stsd.len());
    let entry = &stsd[8..entry_end];
    let entry_name = String::from_utf8_lossy(entry_type).to_string();
    match entry_type {
        b"alac" => Some(CodecInfo {
            codec: "ALAC".into(),
            detail: "stsd=alac（Apple Lossless）".into(),
            chromium_supported: false,
        }),
        b"mp4a" => {
            // AudioSampleEntry 之後嘅子 box 入面搵 esds（可能喺
            // entry 尾部，前面有 channelcount/samplesize 等欄位，
            // 直接喺成個 entry 範圍掃 box 唔穩陣——欄位唔係 box
            // 結構。改為喺 entry 資料入面搜尋 "esds" 簽名再驗證
            // 大小合理，實務上可靠。）
            let mut oti = None;
            let mut aot = None;
            if let Some(pos) = find_subslice(entry, b"esds") {
                if pos >= 4 {
                    let esds_size = read_u32(entry, pos - 4).unwrap_or(0) as usize;
                    let body_start = pos + 4;
                    let body_end = if esds_size >= 8 {
                        (pos - 4 + esds_size).min(entry.len())
                    } else {
                        entry.len()
                    };
                    if body_start < body_end {
                        let (o, a) = parse_esds(&entry[body_start..body_end]);
                        oti = o;
                        aot = a;
                    }
                }
            }
            let (codec, supported) = aac_profile_name(aot, oti);
            Some(CodecInfo {
                codec,
                detail: format!(
                    "stsd=mp4a, esds objectType={}, audioObjectType={}",
                    oti.map(|v| format!("0x{:02X}", v)).unwrap_or_else(|| "?".into()),
                    aot.map(|v| v.to_string()).unwrap_or_else(|| "?".into())
                ),
                chromium_supported: supported,
            })
        }
        b"Opus" => Some(CodecInfo {
            codec: "Opus (in MP4)".into(),
            detail: "stsd=Opus".into(),
            chromium_supported: false,
        }),
        b"fLaC" => Some(CodecInfo {
            codec: "FLAC (in MP4)".into(),
            detail: "stsd=fLaC".into(),
            chromium_supported: false,
        }),
        b"ec-3" => Some(CodecInfo {
            codec: "Dolby Digital Plus (E-AC-3)".into(),
            detail: "stsd=ec-3".into(),
            chromium_supported: false,
        }),
        b"ac-3" => Some(CodecInfo {
            codec: "Dolby Digital (AC-3)".into(),
            detail: "stsd=ac-3".into(),
            chromium_supported: false,
        }),
        b".mp3" => Some(CodecInfo {
            codec: "MP3 (in MP4)".into(),
            detail: "stsd=.mp3".into(),
            chromium_supported: true,
        }),
        b"sowt" | b"twos" | b"in24" | b"in32" | b"fl32" | b"fl64" | b"lpcm" => {
            Some(CodecInfo {
                codec: format!("PCM ({})", entry_name),
                detail: format!("stsd={}", entry_name),
                chromium_supported: false,
            })
        }
        _ => Some(CodecInfo {
            codec: format!("未知 codec ({})", entry_name),
            detail: format!("stsd={}", entry_name),
            chromium_supported: false,
        }),
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w == needle)
}

/// 讀檔案偵測 codec：moov 可能喺頭（faststart）或者尾，兩邊都讀。
/// 只讀頭尾各最多 8MB，唔成個檔載入。
pub fn probe_audio_codec(path: &Path) -> Result<CodecInfo, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    // 逐個 top-level box 跳住搵 moov（moov-at-end 檔案尾段 chunk
    // 唔對齊 box 邊界，舊版掃 tail 基本搵唔到）。只讀 header 跳躍，
    // 搵到 moov 先讀入（上限 16MB）。
    let mut off: u64 = 0;
    let mut boxes_seen: u32 = 0;
    while off + 8 <= len {
        boxes_seen += 1;
        if boxes_seen > 10_000 { break; } // 防超大檔塞滿細 box 逐個 seek
        file.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
        let mut hdr = [0u8; 16];
        let n = file.read(&mut hdr).map_err(|e| e.to_string())?;
        if n < 8 { break; }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let typ = &hdr[4..8];
        let (header, size) = if size32 == 1 {
            if n < 16 { break; }
            let hi = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as u64;
            let lo = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as u64;
            (16u64, (hi << 32) | lo)
        } else if size32 == 0 {
            (8u64, len - off)
        } else {
            (8u64, size32)
        };
        if size < header { break; }
        if typ == b"moov" {
            let read_len = size.min(16 * 1024 * 1024) as usize;
            let mut buf = vec![0u8; read_len];
            file.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
            file.read_exact(&mut buf).map_err(|e| e.to_string())?;
            if let Some(info) = probe_mp4_codec_bytes(&buf) {
                return Ok(info);
            }
            break;
        }
        off = match off.checked_add(size) { Some(v) => v, None => break };
    }
    Err("無法由 MP4 結構偵測 codec（可能唔係 MP4 容器）".to_string())
}

// ---------- 原生解碼 → WAV 快取 ----------

fn decode_cache_dir() -> PathBuf {
    crate::store::app_data_dir().join("decode-cache")
}

fn cache_key(path: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    path.to_string_lossy().hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                dur.as_nanos().hash(&mut hasher);
            }
        }
        // 內容指紋：同大小同 mtime 換咗內容都唔用舊快取。
        if let Ok(mut f) = std::fs::File::open(path) {
            use std::io::{Read, Seek, SeekFrom};
            let mut buf = [0u8; 8192];
            if let Ok(n) = f.read(&mut buf) { buf[..n].hash(&mut hasher); }
            if meta.len() > 8192 && f.seek(SeekFrom::End(-8192)).is_ok() {
                if let Ok(n) = f.read(&mut buf) { buf[..n].hash(&mut hasher); }
            }
        }
    }
    format!("{:016x}", hasher.finish())
}

/// 最長解碼時長上限（秒）：45 分鐘。24-bit 立體聲 48kHz 約
/// 780MB——已經好大；再長嘅檔案拒絕解碼並講明，唔好塞爆磁碟。
const MAX_DECODE_SECS: u64 = 45 * 60;

fn write_wav_header<W: Write + Seek>(
    w: &mut W,
    sample_rate: u32,
    channels: u16,
    data_bytes: u32,
) -> std::io::Result<()> {
    let bits_per_sample: u16 = 24;
    let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = channels * (bits_per_sample / 8);
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_bytes).to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&bits_per_sample.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    Ok(())
}

/// 原生解碼成 WAV 快取檔，回傳快取路徑。已快取就直接回傳。
pub fn decode_to_wav(path: &Path) -> Result<DecodeResult, String> {
    let codec_info = probe_audio_codec(path).unwrap_or(CodecInfo {
        codec: "未知".into(),
        detail: String::new(),
        chromium_supported: false,
    });
    let dir = decode_cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out_path = dir.join(format!("{}.wav", cache_key(path)));
    if out_path.is_file()
        && std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0) > 44
        && std::fs::File::open(&out_path).and_then(|mut f| { let mut h=[0u8;4]; f.read_exact(&mut h).map(|_| h) }).map(|h| &h == b"RIFF").unwrap_or(false)
    {
        // 用緊嘅快取更新 mtime（超過一日先寫），上限清理唔會
        // 將最近播開嗰啲當最舊刪走；順手清走超上限嘅最舊檔。
        if let Ok(m) = std::fs::metadata(&out_path) {
            if m.modified().map(|t| t.elapsed().map(|d| d.as_secs() > 86400).unwrap_or(false)).unwrap_or(false) {
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&out_path) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
            }
        }
        prune_decode_cache_in(&dir, Some(&out_path), DECODE_CACHE_CAP_BYTES);
        return Ok(DecodeResult {
            path: out_path.to_string_lossy().to_string(),
            codec: codec_info.codec.clone(),
            sample_rate: 0,
            channels: 0,
            duration_secs: 0.0,
            cached: true,
        });
    }
    decode_to_wav_fresh(path, &out_path, &codec_info)
}

fn decode_to_wav_fresh(
    path: &Path,
    out_path: &Path,
    codec_info: &CodecInfo,
) -> Result<DecodeResult, String> {
    use symphonia::core::audio::sample::Sample;
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let file = Box::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let mss = MediaSourceStream::new(file, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("原生解碼無法辨認容器：{}", e))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| "原生解碼找不到音訊串流".to_string())?;
    let track_id = track.id;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| "原生解碼找不到 codec 參數".to_string())?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|e| {
            format!(
                "原生解碼不支援此 codec（{}）：{}",
                codec_info.codec, e
            )
        })?;

    // 暫存名加全域序號：同一首歌並行解碼唔共用同一 .part 互相截斷。
    static DECODE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = DECODE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = out_path.with_extension(format!("wav.{}-{}.part", std::process::id(), seq));
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?,
    );
    // 先寫佔位 header，解碼完先知 sample rate / channels / 大小再補。
    write_wav_header(&mut out, 44100, 2, 0).map_err(|e| e.to_string())?;

    let mut sample_rate: u32 = 0;
    let mut channels: u32 = 0;
    let mut total_frames: u64 = 0;
    let mut data_bytes: u64 = 0;
    let mut samples: Vec<i32> = Vec::new();
    let mut decode_errors: u64 = 0;

    let result = (|| -> Result<(), String> {
        loop {
            let packet = match format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(SymError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break
                }
                Err(e) => return Err(format!("原生解碼讀取失敗：{}", e)),
            };
            if packet.track_id != track_id {
                continue;
            }
            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = audio_buf.spec();
                    if sample_rate == 0 {
                        sample_rate = spec.rate();
                        channels = spec.channels().count() as u32;
                        if channels == 0 || channels > 8 {
                            return Err(format!("不支援的聲道數：{}", channels));
                        }
                    }
                    samples.resize(audio_buf.samples_interleaved(), i32::MID);
                    audio_buf.copy_to_slice_interleaved(&mut samples);
                    let frames = if channels > 0 {
                        (samples.len() / channels as usize) as u64
                    } else {
                        0
                    };
                    total_frames += frames;
                    // bytes 上限即時檢查：唔好等全部解完先知超 4GB，
                    // 高取樣率多聲道可以先寫爆磁碟。
                    if data_bytes + (samples.len() as u64) * 3 > u32::MAX as u64 - 36 {
                        return Err("解碼後 WAV 會超過 4GB 上限，已取消".to_string());
                    }
                    if sample_rate > 0
                        && total_frames > MAX_DECODE_SECS * sample_rate as u64
                    {
                        return Err(format!(
                            "檔案太長（超過 {} 分鐘），原生解碼快取會過大，已取消",
                            MAX_DECODE_SECS / 60
                        ));
                    }
                    // i32 → 24-bit packed little-endian。
                    let mut bytes = Vec::with_capacity(samples.len() * 3);
                    for &s in &samples {
                        let v = s >> 8;
                        bytes.push((v & 0xFF) as u8);
                        bytes.push(((v >> 8) & 0xFF) as u8);
                        bytes.push(((v >> 16) & 0xFF) as u8);
                    }
                    out.write_all(&bytes).map_err(|e| e.to_string())?;
                    data_bytes += bytes.len() as u64;
                }
                Err(SymError::DecodeError(_)) => {
                    decode_errors += 1;
                    continue;
                }
                Err(e) => return Err(format!("原生解碼失敗：{}", e)),
            }
        }
        Ok(())
    })();

    if let Err(e) = result {
        drop(out);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if total_frames == 0 || sample_rate == 0 {
        drop(out);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "原生解碼沒有解出任何音訊（codec：{}，解碼錯誤 {} 次）",
            codec_info.codec, decode_errors
        ));
    }
    if data_bytes > u32::MAX as u64 - 36 {
        drop(out);
        let _ = std::fs::remove_file(&tmp_path);
        return Err("解碼後 WAV 超過 4GB 上限，已取消".to_string());
    }
    out.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    write_wav_header(
        &mut out,
        sample_rate,
        channels as u16,
        data_bytes as u32,
    )
    .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    // 原子換名：中途失敗唔會留低半個快取檔俾下次誤用。
    let _ = std::fs::remove_file(out_path);
    std::fs::rename(&tmp_path, out_path).map_err(|e| e.to_string())?;
    if let Some(dir) = out_path.parent() {
        prune_decode_cache_in(dir, Some(out_path), DECODE_CACHE_CAP_BYTES);
    }

    Ok(DecodeResult {
        path: out_path.to_string_lossy().to_string(),
        codec: codec_info.codec.clone(),
        sample_rate,
        channels,
        duration_secs: total_frames as f64 / sample_rate as f64,
        cached: false,
    })
}

/// 解碼快取統計（設定 → 效能顯示用）：總大細 + 檔案數。
/// 只計 .wav 快取檔（.wav.part 係解碼中嘅暫存，唔計、唔刪）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DecodeCacheStats {
    pub bytes: u64,
    pub files: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DecodeCacheClearResult {
    pub freed_bytes: u64,
    pub removed: usize,
    /// 使用中跳過冇刪嘅檔案數（播緊嗰首正用緊嗰個）。
    pub skipped: usize,
}

/// 解碼快取上限（bytes）：一首 4 分鐘 24-bit WAV 約 60MB，
/// 512MB 大約留到最近 8 首；超過刪最舊，播緊嗰首（keep）唔刪。
/// 被刪嗰首下次播要重新解碼一次，之後再入返快取。
pub const DECODE_CACHE_CAP_BYTES: u64 = 512 * 1024 * 1024;

fn prune_decode_cache_in(dir: &Path, keep: Option<&Path>, cap: u64) -> u64 {
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path.extension().map(|e| e == "wav").unwrap_or(false) {
                continue;
            }
            let meta = match entry.metadata() { Ok(m) => m, Err(_) => continue };
            total += meta.len();
            files.push((path, meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)));
        }
    }
    if total <= cap { return 0; }
    files.sort_by(|a, b| a.2.cmp(&b.2));
    let mut freed: u64 = 0;
    for (path, len, _) in files {
        if total - freed <= cap { break; }
        if keep.map(|k| k == path.as_path()).unwrap_or(false) { continue; }
        if std::fs::remove_file(&path).is_ok() { freed += len; }
    }
    freed
}

fn decode_cache_stats_in(dir: &Path) -> DecodeCacheStats {
    let mut stats = DecodeCacheStats { bytes: 0, files: 0 };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.extension().map(|e| e == "wav").unwrap_or(false) {
                stats.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                stats.files += 1;
            }
        }
    }
    stats
}

pub fn decode_cache_stats() -> DecodeCacheStats {
    decode_cache_stats_in(&decode_cache_dir())
}

/// 清除解碼快取：刪晒 .wav 快取檔，唯獨跳過 `keep`（播緊嗰首
/// 正用緊嗰個），唔影響當前播放；刪唔到嘅（例如俾系統鎖住）
/// 都當跳過，唔報錯。原檔永遠唔郁，下次播嗰啲歌會重新解碼。
fn clear_decode_cache_in(dir: &Path, keep: Option<&Path>) -> DecodeCacheClearResult {
    let mut result = DecodeCacheClearResult { freed_bytes: 0, removed: 0, skipped: 0 };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let is_wav = path.extension().map(|e| e == "wav").unwrap_or(false);
            // 解碼中嘅 .part 唔刪（近期修改）；只清超過一小時嘅殘檔。
            let is_part = path.to_string_lossy().ends_with(".part")
                && entry.metadata().and_then(|m| m.modified())
                    .map(|t| t.elapsed().map(|d| d.as_secs() > 3600).unwrap_or(false))
                    .unwrap_or(false);
            if !is_wav && !is_part {
                continue;
            }
            if keep.map(|k| k == path.as_path()).unwrap_or(false) {
                result.skipped += 1;
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if std::fs::remove_file(&path).is_ok() {
                result.freed_bytes += len;
                result.removed += 1;
            } else {
                result.skipped += 1;
            }
        }
    }
    result
}

pub fn clear_decode_cache(keep: Option<&Path>) -> DecodeCacheClearResult {
    clear_decode_cache_in(&decode_cache_dir(), keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_box(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        v.extend_from_slice(typ);
        v.extend_from_slice(body);
        v
    }

    fn make_mp4(entry: Vec<u8>) -> Vec<u8> {
        let mut stsd_body = Vec::new();
        stsd_body.extend_from_slice(&[0, 0, 0, 0]); // version/flags
        stsd_body.extend_from_slice(&1u32.to_be_bytes()); // entry_count
        stsd_body.extend_from_slice(&entry);
        let stbl = make_box(b"stbl", &make_box(b"stsd", &stsd_body));
        let minf = make_box(b"minf", &stbl);
        let mdia = make_box(b"mdia", &minf);
        let trak = make_box(b"trak", &mdia);
        let moov = make_box(b"moov", &trak);
        let ftyp = make_box(b"ftyp", b"M4A \0\0\0\0M4A mp42");
        [ftyp, moov].concat()
    }

    fn audio_entry(typ: &[u8; 4], extra: &[u8]) -> Vec<u8> {
        // AudioSampleEntry 固定欄位（28 byte）+ 子 box。
        let mut body = vec![0u8; 28];
        body.extend_from_slice(extra);
        make_box(typ, &body)
    }

    fn make_esds(oti: u8, aot: u8) -> Vec<u8> {
        // esds FullBox + ES_Descriptor(0x03) > DecoderConfig(0x04)
        // + DecSpecificInfo(0x05, AudioSpecificConfig 頭 5 bit = aot)
        let mut dec_specific = vec![0x05, 2, aot << 3, 0x00];
        let mut dec_config = vec![0x04, 13 + dec_specific.len() as u8, oti];
        dec_config.extend_from_slice(&[0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        dec_config.append(&mut dec_specific);
        let mut es = vec![0x03, (3 + dec_config.len()) as u8, 0, 1, 0];
        es.extend_from_slice(&dec_config);
        let mut body = vec![0, 0, 0, 0];
        body.extend_from_slice(&es);
        make_box(b"esds", &body)
    }

    #[test]
    fn decode_cache_stats_and_clear_skips_in_use() {
        let dir = std::env::temp_dir().join("mp-test-decode-cache");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.wav"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("b.wav"), vec![0u8; 50]).unwrap();
        std::fs::write(dir.join("c.wav.part"), vec![0u8; 999]).unwrap();
        let stats = decode_cache_stats_in(&dir);
        assert_eq!(stats.files, 2);
        assert_eq!(stats.bytes, 150);
        let keep = dir.join("a.wav");
        let res = clear_decode_cache_in(&dir, Some(&keep));
        assert_eq!(res.removed, 2); // b.wav + 殘留 .part 一齊清
        assert_eq!(res.freed_bytes, 1049);
        assert_eq!(res.skipped, 1);
        assert!(keep.is_file());
        assert!(!dir.join("c.wav.part").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_decode_cache_deletes_oldest_keeps_playing() {
        let dir = std::env::temp_dir().join("mp-test-decode-prune");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.wav", "b.wav", "c.wav"] {
            std::fs::write(dir.join(name), vec![0u8; 100]).unwrap();
        }
        // cap 150、keep a.wav：刪最舊嘅非 keep 檔到唔超上限。
        let keep = dir.join("a.wav");
        let freed = prune_decode_cache_in(&dir, Some(&keep), 150);
        assert!(freed >= 100);
        assert!(keep.is_file());
        let stats = decode_cache_stats_in(&dir);
        assert!(stats.bytes <= 200, "{}", stats.bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_detects_alac() {
        let mp4 = make_mp4(audio_entry(b"alac", &[]));
        let info = probe_mp4_codec_bytes(&mp4).unwrap();
        assert_eq!(info.codec, "ALAC");
        assert!(!info.chromium_supported);
    }

    #[test]
    fn probe_detects_aac_lc() {
        let mp4 = make_mp4(audio_entry(b"mp4a", &make_esds(0x40, 2)));
        let info = probe_mp4_codec_bytes(&mp4).unwrap();
        assert_eq!(info.codec, "AAC-LC");
        assert!(info.chromium_supported);
    }

    #[test]
    fn probe_detects_he_aac() {
        let mp4 = make_mp4(audio_entry(b"mp4a", &make_esds(0x40, 5)));
        let info = probe_mp4_codec_bytes(&mp4).unwrap();
        assert_eq!(info.codec, "HE-AAC (SBR)");
        assert!(!info.chromium_supported);
    }

    #[test]
    fn probe_detects_opus_in_mp4() {
        let mp4 = make_mp4(audio_entry(b"Opus", &[]));
        let info = probe_mp4_codec_bytes(&mp4).unwrap();
        assert_eq!(info.codec, "Opus (in MP4)");
        assert!(!info.chromium_supported);
    }

    /// 真檔案解碼測試（手動跑）：MP_DECODE_TEST_FILE=/path/to/file.m4a
    /// cargo test decode_real_file -- --ignored --nocapture
    #[test]
    #[ignore]
    fn decode_real_file() {
        let path = std::env::var("MP_DECODE_TEST_FILE").expect("set MP_DECODE_TEST_FILE");
        let info = probe_audio_codec(Path::new(&path)).unwrap();
        println!("codec: {} ({}) supported={}", info.codec, info.detail, info.chromium_supported);
        let res = decode_to_wav(Path::new(&path)).unwrap();
        println!("decoded: {} sr={} ch={} dur={:.2} cached={}", res.path, res.sample_rate, res.channels, res.duration_secs, res.cached);
        assert!(std::fs::metadata(&res.path).unwrap().len() > 44);
    }

    #[test]
    fn probe_rejects_non_mp4() {
        assert!(probe_mp4_codec_bytes(b"not an mp4 file at all......").is_none());
    }
}
