//! Cross-Platform Native OS Integration:
//! 1. Asynchronous native OS Folder Picker & Save-As Dialogs (`zenity` / `kdialog` / `osascript` / `powershell`)
//!    with automatic graceful fallback to OneText's 120Hz GPU modals.
//! 2. Crash diagnostic hook (`last_crash.log`) & embedded window icon loader.
//! 3. `--install-desktop` cross-platform desktop launcher & icon installer (Linux / SpinelOS / macOS / Windows).

use std::path::PathBuf;

use onetext_gpu::default_cache_dir;
use onetext_workspace::DocId;
use winit::event_loop::EventLoopProxy;

#[derive(Debug)]
pub(crate) enum AppUserEvent {
    FolderPicked(PathBuf),
    FallbackInAppFolderBrowser,
    FilePicked(PathBuf),
    SavePathPicked { doc_id: DocId, path: PathBuf },
    FallbackInAppSaveAs(DocId),
    DialogCancelled,
    CollabWakeup,
    TerminalWakeup,
}

pub(crate) fn install_crash_diagnostic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_dir = default_cache_dir();
        let _ = std::fs::create_dir_all(&log_dir);
        let msg = format!("OneText panic diagnostic:\n{info}\n");
        let _ = std::fs::write(log_dir.join("last_crash.log"), &msg);
        prev_hook(info);
    }));
}

pub(crate) fn spawn_native_folder_picker(
    proxy: EventLoopProxy<AppUserEvent>,
    start_dir: Option<PathBuf>,
) {
    std::thread::spawn(move || {
        use std::process::Command;

        #[cfg(target_os = "linux")]
        {
            let dir_arg = start_dir
                .as_ref()
                .map(|p| format!("{}/", p.display()))
                .unwrap_or_default();

            // 1. Try GTK `zenity` native graphical folder chooser
            let mut zenity_cmd = Command::new("zenity");
            zenity_cmd
                .arg("--file-selection")
                .arg("--directory")
                .arg("--title=选择要打开的项目目录 — OneText");
            if !dir_arg.is_empty() {
                zenity_cmd.arg(format!("--filename={dir_arg}"));
            }
            if let Ok(output) = zenity_cmd.output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_dir() {
                        let _ = proxy.send_event(AppUserEvent::FolderPicked(p));
                    }
                }
                return;
            }

            // 2. Try KDE `kdialog`
            let mut kdialog_cmd = Command::new("kdialog");
            kdialog_cmd.arg("--getexistingdirectory");
            if let Some(ref p) = start_dir {
                kdialog_cmd.arg(p);
            }
            if let Ok(output) = kdialog_cmd.output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_dir() {
                        let _ = proxy.send_event(AppUserEvent::FolderPicked(p));
                    }
                }
                return;
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = Command::new("osascript")
                .arg("-e")
                .arg("POSIX path of (choose folder with prompt \"选择要打开的项目目录 — OneText\")")
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_dir() {
                        let _ = proxy.send_event(AppUserEvent::FolderPicked(p));
                    }
                }
                return;
            }
        }

        #[cfg(target_os = "windows")]
        {
            let script = "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.FolderBrowserDialog; if ($f.ShowDialog() -eq 'OK') { Write-Output $f.SelectedPath }";
            if let Ok(output) = Command::new("powershell")
                .args(["-NoProfile", "-Command", script])
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_dir() {
                        let _ = proxy.send_event(AppUserEvent::FolderPicked(p));
                    }
                }
                return;
            }
        }

        let _ = start_dir;
        let _ = proxy.send_event(AppUserEvent::FallbackInAppFolderBrowser);
    });
}

pub(crate) fn spawn_native_file_picker(
    proxy: EventLoopProxy<AppUserEvent>,
    start_dir: Option<PathBuf>,
) {
    std::thread::spawn(move || {
        use std::process::Command;

        #[cfg(target_os = "linux")]
        {
            let dir_arg = start_dir
                .as_ref()
                .filter(|p| p.is_dir())
                .map(|p| format!("{}/", p.display()));
            let mut zenity_cmd = Command::new("zenity");
            zenity_cmd
                .arg("--file-selection")
                .arg("--title=打开文件 — OneText");
            if let Some(ref d) = dir_arg {
                zenity_cmd.arg(format!("--filename={d}"));
            }
            if let Ok(output) = zenity_cmd.output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_file() {
                        let _ = proxy.send_event(AppUserEvent::FilePicked(p));
                        return;
                    }
                }
                let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                return;
            }
            let kdir = start_dir
                .as_ref()
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".to_string());
            if let Ok(output) = Command::new("kdialog")
                .args(["--getopenfilename", &kdir])
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_file() {
                        let _ = proxy.send_event(AppUserEvent::FilePicked(p));
                        return;
                    }
                }
                let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                return;
            }
        }

        #[cfg(target_os = "macos")]
        {
            let script = if let Some(ref d) = start_dir
                && d.is_dir()
            {
                let escaped_dir = d.to_string_lossy().replace('"', "\\\"");
                format!(
                    "POSIX path of (choose file with prompt \"打开文件 — OneText\" default location POSIX file \"{escaped_dir}\")"
                )
            } else {
                "POSIX path of (choose file with prompt \"打开文件 — OneText\")".to_string()
            };
            if let Ok(output) = Command::new("osascript").arg("-e").arg(script).output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_file() {
                        let _ = proxy.send_event(AppUserEvent::FilePicked(p));
                        return;
                    }
                }
                let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                return;
            }
        }

        #[cfg(target_os = "windows")]
        {
            let init_dir = start_dir
                .as_ref()
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().replace('\'', "''"))
                .unwrap_or_default();
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.OpenFileDialog; if ('{init_dir}' -ne '') {{ $f.InitialDirectory = '{init_dir}' }}; if ($f.ShowDialog() -eq 'OK') {{ Write-Output $f.FileName }}"
            );
            if let Ok(output) = Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    let p = PathBuf::from(&chosen);
                    if !chosen.is_empty() && p.is_file() {
                        let _ = proxy.send_event(AppUserEvent::FilePicked(p));
                        return;
                    }
                }
                let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                return;
            }
        }

        let _ = start_dir;
        let _ = proxy.send_event(AppUserEvent::DialogCancelled);
    });
}

pub(crate) fn spawn_native_save_file_picker(
    proxy: EventLoopProxy<AppUserEvent>,
    doc_id: DocId,
    base_dir: PathBuf,
    suggested_name: String,
) {
    std::thread::spawn(move || {
        use std::process::Command;

        let default_full = base_dir.join(&suggested_name);

        #[cfg(target_os = "linux")]
        {
            let mut zenity_cmd = Command::new("zenity");
            zenity_cmd
                .arg("--file-selection")
                .arg("--save")
                .arg("--title=保存文件 — OneText")
                .arg(format!("--filename={}", default_full.display()));
            if let Ok(output) = zenity_cmd.output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !chosen.is_empty() {
                        let _ = proxy.send_event(AppUserEvent::SavePathPicked {
                            doc_id,
                            path: PathBuf::from(chosen),
                        });
                    } else {
                        let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    }
                    return;
                } else if output.status.code() == Some(1) {
                    let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    return;
                }
            }

            let mut kdialog_cmd = Command::new("kdialog");
            kdialog_cmd.arg("--getsavefilename").arg(&default_full);
            if let Ok(output) = kdialog_cmd.output() {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !chosen.is_empty() {
                        let _ = proxy.send_event(AppUserEvent::SavePathPicked {
                            doc_id,
                            path: PathBuf::from(chosen),
                        });
                    } else {
                        let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    }
                    return;
                } else if output.status.code() == Some(1) {
                    let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    return;
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            let escaped_name = suggested_name.replace('"', "\\\"");
            let escaped_dir = base_dir.to_string_lossy().replace('"', "\\\"");
            let apple_script = format!(
                "POSIX path of (choose file name with prompt \"保存文件 — OneText\" default name \"{escaped_name}\" default location POSIX file \"{escaped_dir}\")"
            );
            if let Ok(output) = Command::new("osascript")
                .arg("-e")
                .arg(apple_script)
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !chosen.is_empty() {
                        let _ = proxy.send_event(AppUserEvent::SavePathPicked {
                            doc_id,
                            path: PathBuf::from(chosen),
                        });
                    } else {
                        let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    }
                } else {
                    let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                }
                return;
            }
        }

        #[cfg(target_os = "windows")]
        {
            let escaped_dir = base_dir.to_string_lossy().replace('\'', "''");
            let escaped_name = suggested_name.replace('\'', "''");
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.SaveFileDialog; $f.InitialDirectory = '{escaped_dir}'; $f.FileName = '{escaped_name}'; if ($f.ShowDialog() -eq 'OK') {{ Write-Output $f.FileName }}"
            );
            if let Ok(output) = Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .output()
            {
                if output.status.success() {
                    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !chosen.is_empty() {
                        let _ = proxy.send_event(AppUserEvent::SavePathPicked {
                            doc_id,
                            path: PathBuf::from(chosen),
                        });
                    } else {
                        let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                    }
                } else {
                    let _ = proxy.send_event(AppUserEvent::DialogCancelled);
                }
                return;
            }
        }

        let _ = default_full;
        let _ = proxy.send_event(AppUserEvent::FallbackInAppSaveAs(doc_id));
    });
}

pub(crate) fn load_embedded_window_icon() -> Option<winit::window::Icon> {
    const ICON_64_PNG: &[u8] = include_bytes!("../../../assets/icons/onetext-64.png");
    let img = image::load_from_memory(ICON_64_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

pub(crate) fn install_cross_platform_desktop_launcher() -> Result<(), String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("无法获取当前可执行文件路径: {e}"))?;

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;

        let home = PathBuf::from(
            std::env::var("HOME").map_err(|_| "未找到 $HOME 环境变量".to_string())?,
        );
        let bin_dir = home.join(".local/bin");
        let target_bin = bin_dir.join("onetext");
        std::fs::create_dir_all(&bin_dir).map_err(|e| format!("创建 ~/.local/bin 失败: {e}"))?;

        if std::fs::canonicalize(&exe_path).ok() != std::fs::canonicalize(&target_bin).ok() {
            let tmp_bin = bin_dir.join(".onetext.install.tmp");
            std::fs::copy(&exe_path, &tmp_bin)
                .map_err(|e| format!("复制可执行文件失败: {e}"))?;
            let _ = std::fs::set_permissions(&tmp_bin, std::fs::Permissions::from_mode(0o755));
            std::fs::rename(&tmp_bin, &target_bin)
                .map_err(|e| format!("安装 ~/.local/bin/onetext 失败: {e}"))?;
        }

        let icon_base = home.join(".local/share/icons/hicolor");
        let scalable_dir = icon_base.join("scalable/apps");
        std::fs::create_dir_all(&scalable_dir).map_err(|e| e.to_string())?;
        std::fs::write(
            scalable_dir.join("dev.onetext.OneText.svg"),
            include_bytes!("../../../assets/icons/onetext.svg"),
        )
        .map_err(|e| e.to_string())?;

        let png_assets: &[(u32, &[u8])] = &[
            (16, include_bytes!("../../../assets/icons/onetext-16.png")),
            (32, include_bytes!("../../../assets/icons/onetext-32.png")),
            (48, include_bytes!("../../../assets/icons/onetext-48.png")),
            (64, include_bytes!("../../../assets/icons/onetext-64.png")),
            (128, include_bytes!("../../../assets/icons/onetext-128.png")),
            (256, include_bytes!("../../../assets/icons/onetext-256.png")),
            (512, include_bytes!("../../../assets/icons/onetext-512.png")),
        ];
        for &(sz, bytes) in png_assets {
            let dir = icon_base.join(format!("{sz}x{sz}/apps"));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("dev.onetext.OneText.png"), bytes)
                .map_err(|e| e.to_string())?;
        }

        let apps_dir = home.join(".local/share/applications");
        std::fs::create_dir_all(&apps_dir).map_err(|e| e.to_string())?;
        let desktop_tpl = include_str!("../../../packaging/linux/dev.onetext.OneText.desktop");
        let desktop_body = desktop_tpl.replace("__ONETEXT_EXEC__", &target_bin.to_string_lossy());
        let desktop_file = apps_dir.join("dev.onetext.OneText.desktop");
        std::fs::write(&desktop_file, desktop_body).map_err(|e| e.to_string())?;

        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps_dir)
            .status();
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&icon_base)
            .status();

        println!("[OK] OneText 桌面应用图标与启动器已安装 (Linux / SpinelOS):");
        println!("  可执行文件 : {}", target_bin.display());
        println!("  应用入口   : {}", desktop_file.display());
        println!(
            "  图标主题   : {}/{{scalable,16x16..512x512}}/apps/dev.onetext.OneText",
            icon_base.display()
        );
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;

        let home = PathBuf::from(
            std::env::var("HOME").map_err(|_| "未找到 $HOME 环境变量".to_string())?,
        );
        let app_dir = home.join("Applications/OneText.app/Contents");
        let macos_dir = app_dir.join("MacOS");
        let res_dir = app_dir.join("Resources");
        std::fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;

        let dst_bin = macos_dir.join("onetext");
        std::fs::copy(&exe_path, &dst_bin).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&dst_bin, std::fs::Permissions::from_mode(0o755));
        std::fs::write(
            res_dir.join("onetext.icns"),
            include_bytes!("../../../assets/icons/onetext.icns"),
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(
            app_dir.join("Info.plist"),
            include_str!("../../../packaging/macos/Info.plist"),
        )
        .map_err(|e| e.to_string())?;
        println!("[OK] OneText.app 已安装至 ~/Applications/OneText.app");
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        let local_app = PathBuf::from(
            std::env::var("LOCALAPPDATA")
                .map_err(|_| "未找到 %LOCALAPPDATA% 环境变量".to_string())?,
        );
        let install_dir = local_app.join("Programs\\OneText");
        std::fs::create_dir_all(&install_dir).map_err(|e| e.to_string())?;
        let dst_exe = install_dir.join("onetext.exe");
        if std::fs::canonicalize(&exe_path).ok() != std::fs::canonicalize(&dst_exe).ok() {
            std::fs::copy(&exe_path, &dst_exe).map_err(|e| e.to_string())?;
        }
        let dst_ico = install_dir.join("onetext.ico");
        std::fs::write(&dst_ico, include_bytes!("../../../assets/icons/onetext.ico"))
            .map_err(|e| e.to_string())?;

        let ps = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $dirs = @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')); \
             foreach ($d in $dirs) {{ \
               $s = $ws.CreateShortcut((Join-Path $d 'OneText.lnk')); \
               $s.TargetPath = '{}'; \
               $s.IconLocation = '{},0'; \
               $s.Save(); \
             }}",
            dst_exe.display(),
            dst_ico.display()
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status();
        println!("[OK] OneText 已安装至桌面与开始菜单: {}", dst_exe.display());
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err("当前操作系统暂不支持自动安装桌面图标".into())
}
