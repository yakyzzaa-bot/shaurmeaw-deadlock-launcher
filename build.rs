use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const ASSETS_TO_COMPRESS: [(&str, &str); 8] = [
    ("assets/icon_128.rgba", "icon_128.rgba.deflate"),
    (
        "assets/valve_official_gameinfo.gi",
        "valve_official_gameinfo.gi.deflate",
    ),
    ("assets/shaurmeaw_preset.gi", "shaurmeaw_preset.gi.deflate"),
    (
        "assets/performance_fps_preset.gi",
        "performance_fps_preset.gi.deflate",
    ),
    ("assets/ultra_fps_preset.gi", "ultra_fps_preset.gi.deflate"),
    (
        "assets/shaurmeaw_autoexec.cfg",
        "shaurmeaw_autoexec.cfg.deflate",
    ),
    ("assets/shaurmeaw_video.txt", "shaurmeaw_video.txt.deflate"),
    (
        "assets/valve_official_video.txt",
        "valve_official_video.txt.deflate",
    ),
];

/// Сжимает встроенные ассеты алгоритмом DEFLATE (уровень 10) в `OUT_DIR` для уменьшения `.exe`.
fn compress_embedded_assets(out_dir: &Path) {
    for (src, dst) in ASSETS_TO_COMPRESS {
        println!("cargo:rerun-if-changed={src}");
        let raw = fs::read(src).unwrap_or_else(|e| panic!("Не удалось прочитать {src}: {e}"));
        let compressed = miniz_oxide::deflate::compress_to_vec(&raw, 10);
        let dst_path = out_dir.join(dst);
        fs::write(&dst_path, &compressed)
            .unwrap_or_else(|e| panic!("Не удалось записать {}: {e}", dst_path.display()));
    }
}

/// Подставляет актуальную 4-компонентную версию в корневой `<assemblyIdentity>` манифеста,
/// не затрагивая версию зависимости `Microsoft.Windows.Common-Controls` (`6.0.0.0`).
fn inject_assembly_version(xml: &str, version_4part: &str) -> String {
    let split_pos = xml.find("<dependency>").unwrap_or(xml.len());
    let (head, tail) = xml.split_at(split_pos);
    let updated_head = if let Some(id_pos) = head.find("<assemblyIdentity") {
        let (before_id, id_and_after) = head.split_at(id_pos);
        if let Some(ver_pos) = id_and_after.find("version=\"") {
            let value_start = ver_pos + "version=\"".len();
            if let Some(rel_end) = id_and_after[value_start..].find('"') {
                let value_end = value_start + rel_end;
                let mut out = String::with_capacity(head.len() + 8);
                out.push_str(before_id);
                out.push_str(&id_and_after[..value_start]);
                out.push_str(version_4part);
                out.push_str(&id_and_after[value_end..]);
                out
            } else {
                head.to_owned()
            }
        } else {
            head.to_owned()
        }
    } else {
        head.to_owned()
    };

    let mut result = String::with_capacity(updated_head.len() + tail.len());
    result.push_str(&updated_head);
    result.push_str(tail);
    result
}

/// Готовит безопасный путь для `.rc` (без `\\?\`, прямые слэши для совместимости с `windres` и `rc.exe`).
/// Если в пути есть не-ASCII или кавычки — возвращает относительное имя файла внутри `OUT_DIR`.
fn escape_rc_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    if stripped.is_ascii() && !stripped.contains('"') {
        stripped.replace('\\', "/")
    } else {
        path.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| s.is_ascii() && !s.contains('"'))
            .unwrap_or("")
            .to_owned()
    }
}

/// Генерирует актуальные `app.manifest`, `app.rc` и копирует `icon.ico` в `OUT_DIR`
/// с версией строго из `CARGO_PKG_VERSION`.
fn prepare_versioned_resources(out_dir: &Path) -> (PathBuf, PathBuf) {
    let pkg_ver = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION не задан");
    let major: u16 = env::var("CARGO_PKG_VERSION_MAJOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let minor: u16 = env::var("CARGO_PKG_VERSION_MINOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let patch: u16 = env::var("CARGO_PKG_VERSION_PATCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let version_4part = format!("{major}.{minor}.{patch}.0");

    // 1. Валидный UTF-8 XML без BOM
    let raw_manifest = fs::read_to_string("assets/app.manifest")
        .expect("Не удалось прочитать assets/app.manifest");
    let clean_manifest = raw_manifest.trim_start_matches('\u{feff}');
    let manifest_out = inject_assembly_version(clean_manifest, &version_4part);
    assert!(
        manifest_out.starts_with("<?xml"),
        "Манифест app.manifest должен начинаться с <?xml без BOM"
    );
    let out_manifest = out_dir.join("app.manifest");
    fs::write(&out_manifest, manifest_out.as_bytes())
        .unwrap_or_else(|e| panic!("Не удалось записать {}: {e}", out_manifest.display()));

    // 2. Копия иконки в OUT_DIR
    let out_ico = out_dir.join("icon.ico");
    fs::copy("assets/icon.ico", &out_ico)
        .unwrap_or_else(|e| panic!("Не удалось скопировать icon.ico в {}: {e}", out_ico.display()));

    // 3. Генерация app.rc с синхронизированным VERSIONINFO и экранированными путями
    let icon_rc = escape_rc_path(&out_ico);
    let manifest_rc = escape_rc_path(&out_manifest);
    let rc_content = format!(
        "1 ICON \"{icon_rc}\"\n\
1 24 \"{manifest_rc}\"\n\
\n\
1 VERSIONINFO\n\
FILEVERSION {major},{minor},{patch},0\n\
PRODUCTVERSION {major},{minor},{patch},0\n\
FILEOS 0x40004\n\
FILETYPE 0x1\n\
BEGIN\n\
  BLOCK \"StringFileInfo\"\n\
  BEGIN\n\
    BLOCK \"040904B0\"\n\
    BEGIN\n\
      VALUE \"CompanyName\", \"ShaurMeaw\"\n\
      VALUE \"FileDescription\", \"ShaurMeaw - Deadlock Launcher\"\n\
      VALUE \"FileVersion\", \"{pkg_ver}\"\n\
      VALUE \"InternalName\", \"ShaurMeaw\"\n\
      VALUE \"LegalCopyright\", \"Copyright (c) 2026 ShaurMeaw\"\n\
      VALUE \"OriginalFilename\", \"ShaurMeaw.exe\"\n\
      VALUE \"ProductName\", \"ShaurMeaw\"\n\
      VALUE \"ProductVersion\", \"{pkg_ver}\"\n\
      VALUE \"Comments\", \"Custom Deadlock launcher and config manager\"\n\
    END\n\
  END\n\
  BLOCK \"VarFileInfo\"\n\
  BEGIN\n\
    VALUE \"Translation\", 0x0409, 1200\n\
  END\n\
END\n"
    );

    let out_rc = out_dir.join("app.rc");
    fs::write(&out_rc, rc_content.as_bytes())
        .unwrap_or_else(|e| panic!("Не удалось записать {}: {e}", out_rc.display()));

    (out_rc, out_manifest)
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse_sdk_ver(name: &str) -> Vec<u32> {
    name.split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

fn scan_kits_bin_for_rc(bin_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(bin_dir).ok()?;
    let mut candidates: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let rc = path.join("x64").join("rc.exe");
        if rc.is_file() {
            let ver_name = entry.file_name().to_string_lossy().into_owned();
            candidates.push((parse_sdk_ver(&ver_name), rc));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

/// Ищет компилятор ресурсов для MSVC (`rc.exe` из Windows SDK или `llvm-rc.exe`).
/// Возвращает `(путь_к_утилите, is_llvm_rc)`.
fn find_msvc_rc() -> Option<(PathBuf, bool)> {
    if let Ok(rc_env) = env::var("RC") {
        let trimmed = rc_env.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let is_llvm = trimmed.to_ascii_lowercase().contains("llvm-rc");
            if p.is_file() {
                return Some((p, is_llvm));
            }
            if let Some(found) = find_in_path(trimmed) {
                return Some((found, is_llvm));
            }
        }
    }

    if let Some(p) = find_in_path("rc.exe") {
        return Some((p, false));
    }

    if let Some(sdk_ver_bin) = env::var_os("WindowsSdkVerBinPath") {
        let base = PathBuf::from(sdk_ver_bin);
        for candidate in [base.join("x64").join("rc.exe"), base.join("rc.exe")] {
            if candidate.is_file() {
                return Some((candidate, false));
            }
        }
    }

    if let Some(sdk_dir) = env::var_os("WindowsSdkDir") {
        let bin = PathBuf::from(sdk_dir).join("bin");
        if let Some(rc) = scan_kits_bin_for_rc(&bin) {
            return Some((rc, false));
        }
        let direct = bin.join("x64").join("rc.exe");
        if direct.is_file() {
            return Some((direct, false));
        }
    }

    for env_key in ["ProgramFiles(x86)", "ProgramW6432", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            let kits_bin = PathBuf::from(pf).join("Windows Kits").join("10").join("bin");
            if let Some(rc) = scan_kits_bin_for_rc(&kits_bin) {
                return Some((rc, false));
            }
        }
    }

    if let Some(p) = find_in_path("llvm-rc.exe") {
        return Some((p, true));
    }

    None
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR не задан"));
    compress_embedded_assets(&out_dir);

    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let (_out_rc, _out_manifest) = prepare_versioned_resources(&out_dir);
    let out_dir_str = out_dir.to_str().expect("некорректный UTF-8 путь OUT_DIR");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "gnu" {
        let obj = out_dir.join("app_icon.o");
        let windres = env::var("WINDRES")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "windres.exe".to_owned());

        let status = Command::new(&windres)
            .current_dir(&out_dir)
            .args([
                "--use-temp-file",
                "--include-dir",
                out_dir_str,
                "--input",
                "app.rc",
                "--input-format",
                "rc",
                "--output",
                "app_icon.o",
                "--output-format",
                "coff",
                "--target",
                "pe-x86-64",
            ])
            .status()
            .unwrap_or_else(|e| {
                panic!("Не удалось запустить {windres} для встраивания ресурсов: {e}")
            });

        assert!(
            status.success() && obj.is_file(),
            "{windres} завершился с ошибкой: {status}"
        );

        println!("cargo:rustc-link-arg-bin=ShaurMeaw={}", obj.display());
    } else if target_env == "msvc" {
        if let Some((rc_exe, is_llvm_rc)) = find_msvc_rc() {
            let res_path = out_dir.join("app.res");
            let mut cmd = Command::new(&rc_exe);
            cmd.current_dir(&out_dir);
            if is_llvm_rc {
                cmd.args(["/I", out_dir_str, "/FO", "app.res", "app.rc"]);
            } else {
                cmd.args(["/nologo", "/I", out_dir_str, "/fo", "app.res", "app.rc"]);
            }

            let status = cmd.status().unwrap_or_else(|e| {
                panic!(
                    "Не удалось запустить {} для встраивания ресурсов MSVC: {e}",
                    rc_exe.display()
                )
            });

            assert!(
                status.success() && res_path.is_file(),
                "{} завершился с ошибкой: {status}",
                rc_exe.display()
            );

            // Отключаем авто-манифест линкера, чтобы не конфликтовал с ресурсом `1 24` из `app.res`
            println!("cargo:rustc-link-arg-bin=ShaurMeaw=/MANIFEST:NO");
            println!("cargo:rustc-link-arg-bin=ShaurMeaw=/DEPENDENTLOADFLAG:0x800");
            println!("cargo:rustc-link-arg-bin=ShaurMeaw={}", res_path.display());
        } else if env::var_os("GITHUB_ACTIONS").is_some() || env::var_os("CI").is_some() {
            panic!("Не найден rc.exe / llvm-rc.exe для встраивания ресурсов MSVC в CI");
        } else {
            println!("cargo:warning=Не найден rc.exe / llvm-rc.exe — ресурсы (иконка/манифест/VERSIONINFO) для MSVC не встроены");
        }
    }
}
