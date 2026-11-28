//! Command-line flags answered without opening a window.

use std::process::Command;

#[test]
fn version_prints_the_name_and_version_and_exits() {
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_tableshift"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success(), "{flag}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("tableshift {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}
