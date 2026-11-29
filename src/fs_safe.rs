//! Безопасные файловые операции: атомарная запись, retry при блокировках Steam/ОС и не-UTF8 чтение.

use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
const RETRY_DELAYS_MS: [u64; 4] = [150, 250, 350, 450];
const MAX_FILENAME_CHARS: usize = 100;
const MAX_PREALLOC_BYTES: u64 = 64 * 1024 * 1024;
pub const IO_BUF_CAPACITY: usize = 32 * 1024;
pub const STREAM_CHUNK_SIZE: usize = 64 * 1024;

/// Снимает атрибут `Только чтение` (Read-Only), если файл существует и доступен.
#[allow(clippy::permissions_set_readonly_false)]
pub fn clear_readonly(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

fn is_transient_lock_err(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
        if matches!(err.raw_os_error(), Some(5 | 32 | 33)) {
            return true;
        }
    }
    false
}

/// Открывает файл на чтение с повторными попытками при временной блокировке Steam/ОС.
pub fn open_file_with_retry(path: &Path) -> std::io::Result<File> {
    for delay_opt in RETRY_DELAYS_MS
        .iter()
        .copied()
        .map(Some)
        .chain(std::iter::once(None))
    {
        match File::open(path) {
            Ok(file) => return Ok(file),
            Err(e) if is_transient_lock_err(&e) => {
                if let Some(ms) = delay_opt {
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                return Err(e);
            }
            Err(e) => return Err(e),
        }
    }
    File::open(path)
}

/// Читает байты файла в переиспользуемый буфер через `BufReader` с retry и предварительным `reserve`.
pub fn read_bytes_into_with_retry(path: &Path, out: &mut Vec<u8>) -> std::io::Result<()> {
    let mut last_err: Option<std::io::Error> = None;
    for delay_opt in RETRY_DELAYS_MS
        .iter()
        .copied()
        .map(Some)
        .chain(std::iter::once(None))
    {
        let res = (|| -> std::io::Result<()> {
            let file = File::open(path)?;
            out.clear();
            if let Ok(meta) = file.metadata() {
                let target = meta.len().min(MAX_PREALLOC_BYTES) as usize;
                if out.capacity() < target {
                    out.reserve(target - out.capacity());
                }
            }
            let mut reader = BufReader::with_capacity(IO_BUF_CAPACITY, file);
            reader.read_to_end(out)?;
            Ok(())
        })();
        match res {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_lock_err(&e) => {
                if let Some(ms) = delay_opt {
                    last_err = Some(e);
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                return Err(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("Не удалось прочитать файл")))
}

/// Читает байты файла с повторными попытками при временной блокировке (например, обновлении Steam).
pub fn read_bytes_with_retry(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    read_bytes_into_with_retry(path, &mut out)?;
    Ok(out)
}

/// Читает текстовый файл в переиспользуемые буферы `byte_buf` и `text_buf` без лишних аллокаций.
pub fn read_text_lossy_into_with_retry(
    path: &Path,
    byte_buf: &mut Vec<u8>,
    text_buf: &mut String,
) -> std::io::Result<()> {
    read_bytes_into_with_retry(path, byte_buf)?;
    text_buf.clear();
    match std::str::from_utf8(byte_buf) {
        Ok(valid) => text_buf.push_str(valid),
        Err(_) => text_buf.push_str(&String::from_utf8_lossy(byte_buf)),
    }
    Ok(())
}

/// Читает текстовый файл с retry и безопасным восстановлением не-UTF8 символов (без падения на CP1251/битых логах).
pub fn read_text_lossy_with_retry(path: &Path) -> std::io::Result<String> {
    let mut byte_buf = Vec::new();
    let mut text_buf = String::new();
    read_text_lossy_into_with_retry(path, &mut byte_buf, &mut text_buf)?;
    Ok(text_buf)
}

/// Атомарно записывает файл через временный `.tmp` и `fs::rename` с retry при блокировках Steam/антивируса.
pub fn atomic_write_with_retry(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if parent != Path::new(".") {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.shaurmeaw_{}_{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(data)?;
        f.flush()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    for delay_opt in RETRY_DELAYS_MS
        .iter()
        .copied()
        .map(Some)
        .chain(std::iter::once(None))
    {
        clear_readonly(path);
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_lock_err(&e) => {
                if let Some(ms) = delay_opt {
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                let _ = fs::remove_file(&tmp_path);
                return Err(e);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(e);
            }
        }
    }

    let _ = fs::remove_file(&tmp_path);
    Err(std::io::Error::other(
        "Не удалось завершить атомарную запись файла",
    ))
}

fn is_reserved_windows_device(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Возвращает `true`, если путь указывает на символическую ссылку или точку повторной обработки.
pub fn is_path_reparse_or_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| is_reparse_or_symlink(&m))
        .unwrap_or(false)
}

/// Убирает префикс `\\?\` (или `\\?\UNC\`) с проверенного локального пути для совместимости с Win32 Shell/COM и `Command`.
pub fn strip_win32_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
        {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Безопасно читает импортируемый текстовый файл: блокирует симлинки/junctions и файлы больше `max_bytes`.
pub fn read_safe_import_text(src: &Path, max_bytes: u64) -> Result<String, String> {
    if is_path_reparse_or_symlink(src) {
        return Err(format!(
            "Импорт через символическую ссылку заблокирован: {}",
            src.display()
        ));
    }
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("Не удалось прочитать {}: {e}", src.display()))?;
    if !meta.is_file() {
        return Err(format!("Путь не является обычным файлом: {}", src.display()));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "Файл слишком большой ({} байт, максимум {} байт)",
            meta.len(),
            max_bytes
        ));
    }
    read_text_lossy_with_retry(src)
        .map_err(|e| format!("Не удалось прочитать {}: {e}", src.display()))
}

fn validate_windows_segment(seg_s: &str) -> Result<(), String> {
    if seg_s.is_empty()
        || seg_s == "."
        || seg_s == ".."
        || seg_s.chars().any(|c| c == '\0' || c.is_control())
        || seg_s.ends_with(' ')
        || seg_s.ends_with('.')
    {
        return Err(format!("Недопустимое имя сегмента пути «{seg_s}»"));
    }
    let stem = seg_s.split('.').next().unwrap_or(seg_s).trim();
    if is_reserved_windows_device(stem) {
        return Err(format!("Имя «{seg_s}» зарезервировано системой Windows"));
    }
    Ok(())
}

/// Нормализует и проверяет безопасное имя файла для профилей и пресетов Windows.
pub fn sanitize_filename(raw: &str) -> Result<String, String> {
    let mut cleaned: String = raw
        .trim()
        .chars()
        .filter(|&c| {
            c != '\0'
                && !c.is_control()
                && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", ".");
    }
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let capped: String = trimmed.chars().take(MAX_FILENAME_CHARS).collect();
    let clean = capped.trim().trim_matches('.').trim().to_owned();
    if clean.is_empty() {
        return Err("Введите корректное название".into());
    }
    let device_stem = clean.split('.').next().unwrap_or(&clean).trim();
    if is_reserved_windows_device(device_stem) {
        return Err(format!("Имя «{clean}» зарезервировано системой Windows"));
    }
    Ok(clean)
}

/// Проверяет через `canonicalize()`, что `target` не содержит `..`/симлинков и лежит строго внутри `allowed_root`.
pub fn ensure_safe_path_within(target: &Path, allowed_root: &Path) -> Result<PathBuf, String> {
    if target.as_os_str().is_empty() || allowed_root.as_os_str().is_empty() {
        return Err("Путь не может быть пустым".into());
    }
    if target.to_string_lossy().contains('\0') || allowed_root.to_string_lossy().contains('\0') {
        return Err("Путь содержит недопустимый нулевой байт".into());
    }
    if target
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("Относительный переход '..' в пути заблокирован".into());
    }

    let file_name = target
        .file_name()
        .ok_or_else(|| "В пути отсутствует имя файла".to_owned())?;
    let file_name_s = file_name.to_string_lossy();
    validate_windows_segment(&file_name_s)?;

    fs::create_dir_all(allowed_root).map_err(|e| {
        format!(
            "Не удалось подготовить корневую папку {}: {e}",
            allowed_root.display()
        )
    })?;
    let canon_root = fs::canonicalize(allowed_root).map_err(|e| {
        format!(
            "Не удалось канонизировать корневую папку {}: {e}",
            allowed_root.display()
        )
    })?;

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(allowed_root);
    if !parent.exists() {
        let existing_ancestor = parent
            .ancestors()
            .find(|a| !a.as_os_str().is_empty() && a.exists())
            .ok_or_else(|| {
                "Родительская директория не существует и выходит за пределы разрешённой папки"
                    .to_owned()
            })?;
        if let Ok(meta) = fs::symlink_metadata(existing_ancestor) {
            if is_reparse_or_symlink(&meta) {
                return Err(
                    "Операции через символические ссылки и точки повторной обработки заблокированы"
                        .into(),
                );
            }
        }
        let canon_existing = fs::canonicalize(existing_ancestor).map_err(|e| {
            format!(
                "Не удалось канонизировать папку {}: {e}",
                existing_ancestor.display()
            )
        })?;
        if !canon_existing.starts_with(&canon_root) {
            return Err("Попытка записи за пределы разрешённой директории заблокирована".into());
        }
        if let Ok(rel) = parent.strip_prefix(existing_ancestor) {
            for comp in rel.components() {
                if let Component::Normal(seg) = comp {
                    validate_windows_segment(&seg.to_string_lossy())?;
                }
            }
        }
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать папку {}: {e}", parent.display()))?;
    }
    let canon_parent = fs::canonicalize(parent)
        .map_err(|e| format!("Не удалось канонизировать папку {}: {e}", parent.display()))?;
    if !canon_parent.starts_with(&canon_root) {
        return Err("Попытка записи за пределы разрешённой директории заблокирована".into());
    }

    let canon_target = canon_parent.join(file_name);
    for candidate in [target, canon_target.as_path()] {
        if let Ok(meta) = fs::symlink_metadata(candidate) {
            if is_reparse_or_symlink(&meta) {
                return Err(
                    "Операции через символические ссылки и точки повторной обработки заблокированы"
                        .into(),
                );
            }
            let existing = fs::canonicalize(candidate).map_err(|e| {
                format!(
                    "Не удалось проверить канонический путь {}: {e}",
                    candidate.display()
                )
            })?;
            if !existing.starts_with(&canon_root) {
                return Err("Целевой файл ведёт за пределы разрешённой директории".into());
            }
        }
    }

    Ok(canon_target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_atomic_write_replaces_readonly_and_reads_lossy() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_fs_safe_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();

        let target = root.join("конфиг с пробелами.gi");
        fs::write(&target, b"old").unwrap();
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms).unwrap();

        let payload = [b'O', b'K', b'\n', 0xC0, 0xC1, b'\n'];
        atomic_write_with_retry(&target, &payload).unwrap();

        assert_eq!(read_bytes_with_retry(&target).unwrap(), payload);
        let lossy = read_text_lossy_with_retry(&target).unwrap();
        assert!(lossy.starts_with("OK\n"));
        assert!(lossy.contains('\u{FFFD}'));

        let leftover_tmp = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
        assert!(!leftover_tmp, "Временный .tmp файл не должен оставаться");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_sanitize_filename_blocks_reserved_windows_names() {
        assert!(sanitize_filename("CON").is_err());
        assert!(sanitize_filename("nul").is_err());
        assert!(sanitize_filename("COM1.txt").is_err());
        assert!(sanitize_filename("CONIN$").is_err());
        assert!(sanitize_filename("CONOUT$").is_err());
        assert!(sanitize_filename("  ...  ").is_err());
        assert_eq!(sanitize_filename("..\\evil\\CON:test\0name").unwrap(), "evilCONtestname");
        assert_eq!(sanitize_filename("Мой пресет 2026\r\n").unwrap(), "Мой пресет 2026");
        let long_name = "А".repeat(140);
        assert_eq!(sanitize_filename(&long_name).unwrap().chars().count(), MAX_FILENAME_CHARS);
    }

    #[test]
    fn test_ensure_safe_path_within_blocks_traversal_and_allows_inside() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_safe_path_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let presets = root.join("presets");
        let outside = root.join("outside.txt");
        fs::create_dir_all(&presets).unwrap();
        fs::write(&outside, b"secret").unwrap();

        let ok_path = ensure_safe_path_within(&presets.join("my_preset.gi"), &presets).unwrap();
        assert!(ok_path.ends_with("my_preset.gi"));

        assert!(ensure_safe_path_within(&presets.join("..").join("outside.txt"), &presets).is_err());
        assert!(ensure_safe_path_within(&outside, &presets).is_err());
        assert!(ensure_safe_path_within(&presets.join("CON.gi"), &presets).is_err());
        assert!(ensure_safe_path_within(&presets.join("gameinfo.gi."), &presets).is_err());
        assert!(ensure_safe_path_within(&presets.join("gameinfo.gi "), &presets).is_err());
        assert!(ensure_safe_path_within(&presets.join("CON").join("test.gi"), &presets).is_err());
        assert!(!presets.join("CON").exists());

        let outside_new = root.join("outside_new").join("sub").join("evil.txt");
        assert!(ensure_safe_path_within(&outside_new, &presets).is_err());
        assert!(
            !root.join("outside_new").exists(),
            "Папка вне разрешённой директории не должна создаваться при отклонении пути"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_strip_verbatim_and_safe_import_limit() {
        assert_eq!(
            strip_win32_verbatim_prefix(Path::new(r"\\?\C:\Games\ShaurMeaw.exe")),
            PathBuf::from(r"C:\Games\ShaurMeaw.exe")
        );
        assert_eq!(
            strip_win32_verbatim_prefix(Path::new(r"\\?\UNC\srv\share\a.exe")),
            PathBuf::from(r"\\srv\share\a.exe")
        );

        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_safe_import_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let big = root.join("big.cfg");
        fs::write(&big, vec![b'a'; 128]).unwrap();
        assert!(read_safe_import_text(&big, 64).is_err());
        assert_eq!(read_safe_import_text(&big, 128).unwrap().len(), 128);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_read_into_reuses_buffers_without_shrinking() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_fs_buf_reuse_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();

        let big_file = root.join("big.txt");
        let small_file = root.join("small.txt");
        let big_payload = "A".repeat(48 * 1024);
        fs::write(&big_file, &big_payload).unwrap();
        fs::write(&small_file, b"hello").unwrap();

        let mut bytes = Vec::new();
        let mut text = String::new();
        read_text_lossy_into_with_retry(&big_file, &mut bytes, &mut text).unwrap();
        let cap_after_big = bytes.capacity();
        let ptr_after_big = bytes.as_ptr();
        assert_eq!(text.len(), big_payload.len());

        read_text_lossy_into_with_retry(&small_file, &mut bytes, &mut text).unwrap();
        assert_eq!(text, "hello");
        assert_eq!(bytes.capacity(), cap_after_big);
        assert_eq!(bytes.as_ptr(), ptr_after_big);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_windows_reserved_devices_and_traversal_edge_cases() {
        let root = std::env::temp_dir().join(format!(
            "shaurmeaw_fs_edge_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let allowed = root.join("presets");
        fs::create_dir_all(&allowed).unwrap();

        for stem in [
            "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM5", "COM9",
            "LPT0", "LPT1", "LPT4", "LPT9", "nUl", "cOm1", "lpt9",
        ] {
            assert!(
                is_reserved_windows_device(stem),
                "{stem} должно распознаваться как зарезервированное устройство Windows"
            );
        }

        for name in [
            "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM5", "COM9",
            "LPT0", "LPT1", "LPT4", "LPT9", "nUl.cfg", "cOm1.gi", "lpt9.txt", "CON .gi",
        ] {
            assert!(
                ensure_safe_path_within(&allowed.join(name), &allowed).is_err(),
                "{name} должно отклоняться ensure_safe_path_within"
            );
        }

        assert!(!is_reserved_windows_device("CONSOLE"));
        assert!(!is_reserved_windows_device("COM10"));
        assert!(!is_reserved_windows_device("LPT10"));

        // Вложенный traversal и NUL-байт отклоняются
        assert!(ensure_safe_path_within(
            &allowed.join("sub").join("..").join("..").join("escape.txt"),
            &allowed
        )
        .is_err());
        assert!(ensure_safe_path_within(
            Path::new(&format!("{}\\bad\0name.gi", allowed.display())),
            &allowed
        )
        .is_err());

        // sanitize_filename: очистка недопустимых символов и отказ от зарезервированных имён
        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("..").is_err());
        assert!(sanitize_filename("nul").is_err());
        assert!(sanitize_filename("nUl.cfg").is_err());
        assert!(sanitize_filename("COM1").is_err());
        assert_eq!(sanitize_filename("  ..preset.. ").unwrap(), "preset");
        assert_eq!(sanitize_filename("My:Preset*v2?").unwrap(), "MyPresetv2");
        assert!(ensure_safe_path_within(&allowed.join("preset."), &allowed).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
