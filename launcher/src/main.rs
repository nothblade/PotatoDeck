// pd-launch: the command line around `launch`: any 64-bit program, any DLL.

mod launch;

use std::path::PathBuf;

use launch::{log, run, Args};

fn parse_args() -> Result<Args, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.len() < 2 {
        return Err(
            "usage: pd-launch.exe <target.exe> <dll path> [--cwd <dir>] [--wait] [-- args...]"
                .into(),
        );
    }
    let target = PathBuf::from(&raw[0]);
    let dll = PathBuf::from(&raw[1]);
    let mut cwd = None;
    let mut wait = false;
    let mut target_args = Vec::new();

    let mut i = 2;
    while i < raw.len() {
        match raw[i].as_str() {
            "--cwd" => {
                i += 1;
                if i >= raw.len() {
                    return Err("--cwd needs a directory".into());
                }
                cwd = Some(PathBuf::from(&raw[i]));
            }
            "--wait" => wait = true,
            "--" => {
                target_args = raw[i + 1..].to_vec();
                break;
            }
            other => return Err(format!("unknown option: {}", other)),
        }
        i += 1;
    }

    Ok(Args {
        target,
        dll,
        cwd,
        wait,
        target_args,
    })
}

fn main() {
    let code = match parse_args() {
        Ok(args) => run(args),
        Err(e) => {
            log(&format!("ERROR {}", e));
            2
        }
    };
    std::process::exit(code);
}
