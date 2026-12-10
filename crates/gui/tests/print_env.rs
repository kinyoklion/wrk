//! The wrk-gui that a desktop launch's shell runs (`src/shell_env.rs`) prints
//! its environment between markers and exits, without opening a window.

use std::process::Command;

#[test]
fn it_prints_its_environment_between_markers_without_opening_a_window() {
    let out = Command::new(env!("CARGO_BIN_EXE_wrk-gui"))
        .env("WRK_GUI_PRINT_ENV", "MARK")
        .env("FROM_SHELL", "a=b\nc")
        // Were the marker ignored, the window would fail to open here rather
        // than appear (on Linux).
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let fields: Vec<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    assert_eq!(fields.first(), Some(&&b"MARK"[..]), "{out:?}");
    assert_eq!(fields[fields.len() - 2..], [&b"MARK"[..], &b""[..]]);
    assert!(fields.contains(&&b"FROM_SHELL=a=b\nc"[..]), "{out:?}");
}
