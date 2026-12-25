use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DiscoveredApp {
    pub name: String,
    pub exe_path: String,
    pub source: &'static str,
}

/// Scans standard Windows game/application install directories (Steam, Epic, Program Files)
/// to let the user quickly bind executables to profiles.
pub fn scan_installed_apps() -> Vec<DiscoveredApp> {
    let mut results = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // Common Steam library paths across drives C..G
    for drive in ['C', 'D', 'E', 'F', 'G'] {
        let steam_paths = [
            format!(r"{}:\Program Files (x86)\Steam\steamapps\common", drive),
            format!(r"{}:\SteamLibrary\steamapps\common", drive),
            format!(r"{}:\Games\Steam\steamapps\common", drive),
        ];
        for root in steam_paths {
            scan_one_level_game_dir(Path::new(&root), "Steam", &mut results, &mut seen);
        }

        let epic_paths = [
            format!(r"{}:\Program Files\Epic Games", drive),
            format!(r"{}:\Epic Games", drive),
        ];
        for root in epic_paths {
            scan_one_level_game_dir(Path::new(&root), "Epic Games", &mut results, &mut seen);
        }
    }

    // Well-known desktop apps in Program Files / AppData
    let common_apps: &[(&str, &str)] = &[
        ("Google Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        ("Mozilla Firefox", r"C:\Program Files\Mozilla Firefox\firefox.exe"),
        ("Microsoft Edge", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        ("OBS Studio", r"C:\Program Files\obs-studio\bin\64bit\obs64.exe"),
        ("Visual Studio Code", r"C:\Program Files\Microsoft VS Code\Code.exe"),
        ("Blender", r"C:\Program Files\Blender Foundation\Blender 4.2\blender.exe"),
    ];
    for (name, path) in common_apps {
        if Path::new(path).exists() && seen.insert(path.to_lowercase()) {
            results.push(DiscoveredApp {
                name: (*name).to_string(),
                exe_path: (*path).to_string(),
                source: "Система",
            });
        }
    }

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let user_apps = [
            ("Visual Studio Code", format!(r"{}\Programs\Microsoft VS Code\Code.exe", local_app_data)),
            ("Discord", format!(r"{}\Discord\Update.exe", local_app_data)),
            ("Telegram", format!(r"{}\Telegram Desktop\Telegram.exe", local_app_data)),
        ];
        for (name, path) in user_apps {
            if Path::new(&path).exists() && seen.insert(path.to_lowercase()) {
                results.push(DiscoveredApp {
                    name: name.to_string(),
                    exe_path: path,
                    source: "Пользователь",
                });
            }
        }
    }

    results.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    results
}

fn scan_one_level_game_dir(
    root: &Path,
    source: &'static str,
    out: &mut Vec<DiscoveredApp>,
    seen: &mut std::collections::HashSet<String>,
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let game_dir = entry.path();
        if !game_dir.is_dir() {
            continue;
        }
        let game_name = game_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Game")
            .to_string();

        if let Some(exe) = find_main_executable(&game_dir, 2) {
            let exe_str = exe.to_string_lossy().to_string();
            if seen.insert(exe_str.to_lowercase()) {
                out.push(DiscoveredApp {
                    name: game_name,
                    exe_path: exe_str,
                    source,
                });
            }
        }
    }
}

fn find_main_executable(dir: &Path, max_depth: usize) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    collect_exes(dir, max_depth, &mut best);
    best.map(|(_, p)| p)
}

fn collect_exes(dir: &Path, depth: usize, best: &mut Option<(u64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                let name_lower = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !matches!(
                    name_lower.as_str(),
                    "_commonredist" | "directx" | "vcredist" | "crashreport" | "redist"
                ) {
                    collect_exes(&path, depth - 1, best);
                }
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
        {
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            if fname.contains("unins")
                || fname.contains("crash")
                || fname.contains("redist")
                || fname.contains("setup")
                || fname.contains("dxsetup")
                || fname.contains("vcredist")
                || fname.contains("unitycrash")
            {
                continue;
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if best.as_ref().map(|(s, _)| size > *s).unwrap_or(true) {
                *best = Some((size, path));
            }
        }
    }
}
