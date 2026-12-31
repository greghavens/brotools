//! Unsafe code stays in the helper process.
use std::process::Command;

#[test]
fn neither_the_app_nor_the_engine_can_reach_this_crate() {
    for package in ["brotools", "brotools-engine", "brotools-hosting"] {
        let tree = Command::new(env!("CARGO"))
            .args(["tree", "--locked", "--offline", "--target", "all"])
            .args(["-e", "all", "--prefix", "none", "-p", package])
            .output()
            .unwrap();
        assert!(tree.status.success());
        let tree = String::from_utf8(tree.stdout).unwrap();
        assert!(tree.contains(package));
        for never in ["plugin-native", "clack-host", "clap-sys"] {
            assert!(!tree.contains(never), "{package} reaches {never}");
        }
    }
}
