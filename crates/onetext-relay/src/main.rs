//! Standalone self-hostable `onetext-relay` server binary.

use std::env;
use std::path::PathBuf;

use onetext_relay::{DEFAULT_RELAY_PORT, EmbeddedRelayHandle, RelayServerConfig};

fn main() {
    let mut listen = format!("0.0.0.0:{DEFAULT_RELAY_PORT}");
    let mut data_dir: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "onetext-relay v{}\n\
                     轻量级自托管实时协作中继服务器（支持 E2EE 端到端加密转发、RBAC 权限校验与断线差量同步）\n\n\
                     用法:\n  onetext-relay [选项]\n\n\
                     选项:\n  \
                       -l, --listen <ADDR>     监听地址（默认 0.0.0.0:{DEFAULT_RELAY_PORT}）\n  \
                       -d, --data-dir <PATH>   可选持久化房间日志目录（不传则仅内存运行）\n  \
                       -h, --help              显示此帮助信息",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            "-l" | "--listen" => {
                if let Some(v) = args.next() {
                    listen = v;
                } else {
                    eprintln!("错误: --listen 需要指定监听地址 (例如 0.0.0.0:18765)");
                    std::process::exit(1);
                }
            }
            "-d" | "--data-dir" => {
                if let Some(v) = args.next() {
                    data_dir = Some(PathBuf::from(v));
                } else {
                    eprintln!("错误: --data-dir 需要指定目录路径");
                    std::process::exit(1);
                }
            }
            other => {
                eprintln!("未知参数: {other}（使用 --help 查看用法）");
                std::process::exit(1);
            }
        }
    }

    let cfg = RelayServerConfig {
        bind_addr: listen,
        data_dir: data_dir.clone(),
        max_rooms: 512,
    };

    match EmbeddedRelayHandle::start(cfg) {
        Ok(server) => {
            println!("OneText Relay Server 已启动: ws://{}/ws", server.local_addr());
            if let Some(dir) = data_dir {
                println!("持久化日志目录: {}", dir.display());
            } else {
                println!("模式: 纯内存 E2EE 中继（零落盘）");
            }
            println!("按 Ctrl+C 退出。");
            server.wait_forever();
        }
        Err(err) => {
            eprintln!("启动 onetext-relay 失败: {err}");
            std::process::exit(1);
        }
    }
}
