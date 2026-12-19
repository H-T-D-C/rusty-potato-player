use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

const MAGIC: &[u8; 4] = b"RPPW";
const FORMAT_VERSION: u16 = 2;
const ALGO_VERSION: u16 = 1;
const V1_HEADER_LEN: usize = 48;
const HEADER_LEN: usize = V1_HEADER_LEN + 4;
pub const MAX_PEAKS: usize = 65_536;
pub const DEFAULT_LIMIT_BYTES: u64 = 3 * 1024 * 1024;
pub const DEFAULT_THRESHOLD_MS: u32 = 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheConfig {
    pub dir: PathBuf,
    pub enabled: bool,
    pub threshold: Duration,
    pub limit_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceMeta {
    pub file_size: u64,
    pub modified_ft: u64,
}

impl SourceMeta {
    pub fn from_path(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        Ok(Self {
            file_size: meta.len(),
            modified_ft: meta.last_write_time(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedOverview {
    pub kbps: Option<u32>,
    pub total_frames: u64,
    pub sample_rate: u32,
    pub frames_per_peak: u64,
    pub peaks: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClearReport {
    pub removed_files: usize,
    pub removed_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub files: usize,
    pub bytes: u64,
}

pub fn usage(dir: &Path) -> io::Result<CacheUsage> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(CacheUsage::default()),
        Err(e) => return Err(e),
    };
    let mut result = CacheUsage::default();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_wfp(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            result.files += 1;
            result.bytes = result.bytes.saturating_add(meta.len());
        }
    }
    Ok(result)
}

pub fn cache_dir() -> io::Result<PathBuf> {
    Ok(crate::settings::data_dir()?.join("cache").join("waveform"))
}

pub fn should_save(enabled: bool, elapsed: Duration, threshold: Duration) -> bool {
    enabled && elapsed >= threshold
}

pub fn key_for_path(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let normalized = canonical.to_string_lossy().to_lowercase();
    let hash = fnv1a_128(normalized.as_bytes());
    format!("{hash:032x}")
}

fn fnv1a_128(bytes: &[u8]) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= b as u128;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn cache_file_path(dir: &Path, source_path: &Path) -> PathBuf {
    dir.join(format!("{}.wfp", key_for_path(source_path)))
}

pub fn encode(meta: SourceMeta, overview: &CachedOverview) -> Option<Vec<u8>> {
    if overview.peaks.is_empty()
        || overview.peaks.len() > MAX_PEAKS
        || overview.frames_per_peak == 0
        || !overview.frames_per_peak.is_power_of_two()
        || overview.total_frames == 0
        || overview.total_frames.div_ceil(overview.frames_per_peak) != overview.peaks.len() as u64
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(HEADER_LEN + overview.peaks.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    bytes.extend_from_slice(&ALGO_VERSION.to_le_bytes());
    bytes.extend_from_slice(&meta.file_size.to_le_bytes());
    bytes.extend_from_slice(&meta.modified_ft.to_le_bytes());
    bytes.extend_from_slice(&overview.total_frames.to_le_bytes());
    bytes.extend_from_slice(&overview.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(overview.peaks.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&overview.frames_per_peak.to_le_bytes());
    bytes.extend_from_slice(&overview.kbps.unwrap_or(0).to_le_bytes());
    bytes.extend_from_slice(&overview.peaks);
    Some(bytes)
}

pub fn decode(
    bytes: &[u8],
    expected_meta: SourceMeta,
    expected_frames: u64,
    expected_rate: u32,
) -> Option<CachedOverview> {
    if bytes.len() < V1_HEADER_LEN || &bytes[0..4] != MAGIC {
        return None;
    }
    let format_ver = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let algo_ver = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let (header_len, kbps) = match format_ver {
        1 => (V1_HEADER_LEN, None),
        FORMAT_VERSION => {
            let rate = u32::from_le_bytes(bytes.get(48..HEADER_LEN)?.try_into().ok()?);
            (
                HEADER_LEN,
                (rate > 0 && rate <= i32::MAX as u32).then_some(rate),
            )
        }
        _ => return None,
    };
    if algo_ver != ALGO_VERSION {
        return None;
    }
    let file_size = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let modified_ft = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
    if file_size != expected_meta.file_size || modified_ft != expected_meta.modified_ft {
        return None;
    }
    let total_frames = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    let sample_rate = u32::from_le_bytes(bytes[32..36].try_into().ok()?);
    let peak_count = u32::from_le_bytes(bytes[36..40].try_into().ok()?) as usize;
    let frames_per_peak = u64::from_le_bytes(bytes[40..48].try_into().ok()?);

    if total_frames != expected_frames || sample_rate != expected_rate || total_frames == 0 {
        return None;
    }
    if peak_count == 0 || peak_count > MAX_PEAKS || bytes.len() != header_len + peak_count {
        return None;
    }
    let expected_fpp = total_frames.div_ceil(MAX_PEAKS as u64).next_power_of_two();
    if frames_per_peak != expected_fpp
        || total_frames.div_ceil(frames_per_peak) != peak_count as u64
    {
        return None;
    }

    Some(CachedOverview {
        total_frames,
        sample_rate,
        frames_per_peak,
        kbps,
        peaks: bytes[header_len..].to_vec(),
    })
}

pub fn load(
    config: &CacheConfig,
    source_path: &Path,
    expected_frames: u64,
    expected_rate: u32,
) -> Option<CachedOverview> {
    if !config.enabled {
        return None;
    }
    let meta = SourceMeta::from_path(source_path).ok()?;
    let path = cache_file_path(&config.dir, source_path);
    let bytes = fs::read(&path).ok()?;
    decode(&bytes, meta, expected_frames, expected_rate)
}

pub fn save(
    config: &CacheConfig,
    source_path: &Path,
    overview: &CachedOverview,
    elapsed: Duration,
    epoch: &AtomicU64,
    start_epoch: u64,
) -> io::Result<bool> {
    if !should_save(config.enabled, elapsed, config.threshold)
        || epoch.load(Ordering::Acquire) != start_epoch
    {
        return Ok(false);
    }
    let meta = SourceMeta::from_path(source_path)?;
    let Some(bytes) = encode(meta, overview) else {
        return Ok(false);
    };
    if bytes.len() as u64 > config.limit_bytes {
        return Ok(false);
    }
    fs::create_dir_all(&config.dir)?;
    let key = key_for_path(source_path);
    let target = config.dir.join(format!("{key}.wfp"));
    let tmp = config
        .dir
        .join(format!("{key}.{}.{start_epoch}.tmp", std::process::id()));
    if let Err(err) = fs::write(&tmp, &bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    // Abort commit if a manual clear occurred while writing.
    if epoch.load(Ordering::Acquire) != start_epoch {
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    // Check once more after rename so a concurrent clear never leaves a stale entry.
    if epoch.load(Ordering::Acquire) != start_epoch {
        let _ = fs::remove_file(&target);
        return Ok(false);
    }
    let _ = enforce_limit(&config.dir, config.limit_bytes, Some(&target));
    Ok(true)
}

pub fn enforce_limit(dir: &Path, limit_bytes: u64, keep: Option<&Path>) -> io::Result<ClearReport> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ClearReport::default()),
        Err(e) => return Err(e),
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_wfp(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(size);
        files.push((path, size, modified));
    }
    if total <= limit_bytes {
        return Ok(ClearReport::default());
    }
    files.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    let mut report = ClearReport::default();
    for (path, size, _) in files {
        if total <= limit_bytes {
            break;
        }
        if keep.is_some_and(|k| k == path) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
            report.removed_files += 1;
            report.removed_bytes = report.removed_bytes.saturating_add(size);
        }
    }
    Ok(report)
}

pub fn clear(dir: &Path, epoch: &AtomicU64) -> io::Result<ClearReport> {
    epoch.fetch_add(1, Ordering::AcqRel);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ClearReport::default()),
        Err(e) => return Err(e),
    };
    let mut report = ClearReport::default();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if is_wfp(&path) {
            let size = meta.len();
            if fs::remove_file(&path).is_ok() {
                report.removed_files += 1;
                report.removed_bytes = report.removed_bytes.saturating_add(size);
            }
        } else if is_tmp(&path) {
            let _ = fs::remove_file(&path);
        }
    }
    Ok(report)
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.;
    const MIB: f64 = 1024. * 1024.;
    const GIB: f64 = 1024. * 1024. * 1024.;
    if bytes >= GIB as u64 {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else if bytes >= MIB as u64 {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else if bytes >= KIB as u64 {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn is_wfp(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wfp"))
}

fn is_tmp(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tmp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rusty-potato-wfp-{tag}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn encode_and_decode_validate_header_and_metadata() {
        let meta = SourceMeta {
            file_size: 123_456,
            modified_ft: 133_500_000_000_000_000,
        };
        let overview = CachedOverview {
            kbps: Some(768),
            total_frames: 48_000,
            sample_rate: 48_000,
            frames_per_peak: 1,
            peaks: vec![12; 48_000],
        };
        let encoded = encode(meta, &overview).unwrap();
        assert_eq!(encoded.len(), HEADER_LEN + 48_000);
        assert_eq!(
            decode(&encoded, meta, 48_000, 48_000),
            Some(overview.clone())
        );
        assert_eq!(decode(&encoded[..50], meta, 48_000, 48_000), None);
        let mut legacy = encoded.clone();
        legacy[4] = 1;
        legacy.drain(V1_HEADER_LEN..HEADER_LEN);
        assert_eq!(
            decode(&legacy, meta, 48_000, 48_000),
            Some(CachedOverview {
                kbps: None,
                ..overview
            })
        );

        // Mismatched metadata, format version, or truncated payload must be rejected.
        let other_size = SourceMeta {
            file_size: 999,
            ..meta
        };
        assert_eq!(decode(&encoded, other_size, 48_000, 48_000), None);
        let other_time = SourceMeta {
            modified_ft: meta.modified_ft + 1,
            ..meta
        };
        assert_eq!(decode(&encoded, other_time, 48_000, 48_000), None);

        let mut bad_ver = encoded.clone();
        bad_ver[4] = 3;
        assert_eq!(decode(&bad_ver, meta, 48_000, 48_000), None);
        assert_eq!(
            decode(&encoded[..encoded.len() - 1], meta, 48_000, 48_000),
            None
        );
    }

    #[test]
    fn threshold_boundary_saves_at_or_above_threshold_only_when_enabled() {
        let threshold = Duration::from_secs(1);
        assert!(!should_save(true, Duration::from_millis(999), threshold));
        assert!(should_save(true, Duration::from_millis(1000), threshold));
        assert!(should_save(true, Duration::from_millis(1001), threshold));
        assert!(!should_save(false, Duration::from_secs(10), threshold));
    }

    #[test]
    fn enforce_limit_evicts_oldest_wfp_and_ignores_other_files() {
        let dir = temp_dir("limit");
        let keep_other = dir.join("keep.log");
        fs::write(&keep_other, vec![0u8; 500]).unwrap();

        let a = dir.join("01_old.wfp");
        let b = dir.join("02_mid.wfp");
        let c = dir.join("03_new.wfp");
        fs::write(&a, vec![1u8; 100]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&b, vec![2u8; 100]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&c, vec![3u8; 100]).unwrap();

        let report = enforce_limit(&dir, 200, Some(&c)).unwrap();
        assert_eq!(report.removed_files, 1);
        assert_eq!(report.removed_bytes, 100);
        assert!(!a.exists());
        assert!(b.exists());
        assert!(c.exists());
        assert!(keep_other.exists());
        assert_eq!(
            usage(&dir).unwrap(),
            CacheUsage {
                files: 2,
                bytes: 200
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_clear_reports_counts_and_blocks_in_flight_writeback() {
        let dir = temp_dir("clear");
        let source = dir.join("track.wav");
        fs::write(&source, b"dummy audio file").unwrap();
        let cache_root = dir.join("cache");
        let config = CacheConfig {
            dir: cache_root.clone(),
            enabled: true,
            threshold: Duration::from_secs(1),
            limit_bytes: 1024 * 1024,
        };
        let epoch = AtomicU64::new(0);
        let overview = CachedOverview {
            kbps: None,
            total_frames: 4,
            sample_rate: 48_000,
            frames_per_peak: 1,
            peaks: vec![10, 20, 30, 40],
        };

        // Normal save succeeds when elapsed >= threshold.
        assert!(
            save(
                &config,
                &source,
                &overview,
                Duration::from_secs(1),
                &epoch,
                0
            )
            .unwrap()
        );
        assert_eq!(load(&config, &source, 4, 48_000), Some(overview.clone()));

        // A worker started at epoch 0 must not write back after manual clear advances epoch.
        let cleared = clear(&cache_root, &epoch).unwrap();
        assert_eq!(cleared.removed_files, 1);
        assert_eq!(cleared.removed_bytes, (HEADER_LEN + 4) as u64);
        assert_eq!(epoch.load(Ordering::Acquire), 1);

        assert!(
            !save(
                &config,
                &source,
                &overview,
                Duration::from_secs(2),
                &epoch,
                0
            )
            .unwrap()
        );
        assert_eq!(load(&config, &source, 4, 48_000), None);

        // Single entry larger than limit_bytes is skipped.
        let tiny = CacheConfig {
            limit_bytes: 10,
            ..config
        };
        assert!(!save(&tiny, &source, &overview, Duration::from_secs(2), &epoch, 1).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }
}
