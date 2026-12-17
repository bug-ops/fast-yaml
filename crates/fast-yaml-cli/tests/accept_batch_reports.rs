//! Acceptance tests of batch lint reports and batch `--fix`/`--diff` (#853, #852).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Output;
use tempfile::TempDir;

fn fy(dir: &Path, args: &[&str]) -> Output {
    let mut cmd: Command = cargo_bin_cmd!("fy");
    cmd.current_dir(dir)
        .args(["lint", "--no-config"])
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn sarif_batch_report_lists_results_before_the_tool_in_path_order() {
    let dir = TempDir::new().unwrap();
    for name in ["b.yaml", "a.yaml", "c.yaml"] {
        fs::write(dir.path().join(name), "key: 1\nkey: 2\n").unwrap();
    }
    let out = text(
        &fy(
            dir.path(),
            &["--format", "sarif", "c.yaml", "b.yaml", "a.yaml"],
        )
        .stdout,
    );
    assert!(
        out.find("\"results\"").unwrap() < out.find("\"tool\"").unwrap(),
        "{out}"
    );
    let positions: Vec<usize> = ["/a.yaml", "/b.yaml", "/c.yaml"]
        .iter()
        .map(|name| out.find(name).unwrap())
        .collect();
    assert!(positions.is_sorted(), "{out}");
}

#[test]
fn report_formats_name_failed_files_on_stderr_in_path_order() {
    let dir = TempDir::new().unwrap();
    for name in ["a.yaml", "z.yaml"] {
        fs::write(dir.path().join(name), "a: [\n").unwrap();
    }
    for format in ["parsable", "github", "sarif"] {
        let output = fy(
            dir.path(),
            &["--format", format, "-j", "4", "z.yaml", "a.yaml"],
        );
        let stderr = text(&output.stderr);
        let first = stderr.find("a.yaml").expect("a.yaml is named");
        let second = stderr.find("z.yaml").expect("z.yaml is named");
        assert!(first < second, "{format}: {stderr}");
    }
}

/// Files whose diffs, warnings and errors must come out in the order of the files.
fn mixed_tree(dir: &Path) {
    for i in 0..24 {
        let mut body = String::new();
        // Uneven sizes, so that workers finish out of order
        for line in 0..=(i * 37) % 11 * 200 {
            writeln!(body, "k{line}: {line}   ").unwrap();
        }
        fs::write(dir.join(format!("f{i:02}.yaml")), body).unwrap();
    }
    fs::write(dir.join("f05.yaml"), "a: [\n").unwrap();
    fs::write(dir.join("f11.yaml"), [0xff, 0x00, 0x41]).unwrap();
}

fn contents(dir: &Path) -> Vec<Vec<u8>> {
    (0..24)
        .map(|i| fs::read(dir.join(format!("f{i:02}.yaml"))).unwrap())
        .collect()
}

/// The output of a run with the directory it ran in replaced, so that two runs compare.
fn without_dir(bytes: &[u8], dir: &Path) -> String {
    let canonical = dir.canonicalize().unwrap();
    text(bytes)
        .replace(&canonical.display().to_string(), "<dir>")
        .replace(&dir.display().to_string(), "<dir>")
}

fn assert_same(one: (&Output, &Path), many: (&Output, &Path), what: &str) {
    for (stream, left, right) in [
        ("stdout", &one.0.stdout, &many.0.stdout),
        ("stderr", &one.0.stderr, &many.0.stderr),
    ] {
        assert_eq!(
            without_dir(left, one.1),
            without_dir(right, many.1),
            "{what}: {stream}"
        );
    }
    let (one, many) = (one.0, many.0);
    assert_eq!(one.status.code(), many.status.code(), "{what}: status");
}

/// Passes before the change (the loop is serial); it pins the order a parallel one must keep.
#[test]
fn fix_and_diff_print_and_write_the_same_with_any_number_of_jobs() {
    for extra in [&[][..], &["--max-lint-nodes", "20000"][..]] {
        let (serial, parallel) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        mixed_tree(serial.path());
        mixed_tree(parallel.path());
        for mode in ["--diff", "--fix"] {
            let args = |jobs| [&[mode, "-j", jobs], extra, &["."]].concat();
            let one = fy(serial.path(), &args("1"));
            let many = fy(parallel.path(), &args("8"));
            assert_same((&one, serial.path()), (&many, parallel.path()), mode);
            assert_eq!(contents(serial.path()), contents(parallel.path()), "{mode}");
        }
    }
}

/// Passes before the change; it pins that two names of one inode are never fixed at once.
#[test]
fn hard_linked_names_behave_as_in_a_serial_run() {
    let mut body = String::new();
    for i in 0..3000 {
        writeln!(body, "k{i}: v   ").unwrap();
    }
    let linked = || {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("first.yaml"), &body).unwrap();
        fs::hard_link(
            dir.path().join("first.yaml"),
            dir.path().join("second.yaml"),
        )
        .unwrap();
        fs::write(dir.path().join("other.yaml"), "a: 1   \n").unwrap();
        dir
    };
    let names = ["first.yaml", "second.yaml", "other.yaml"];
    for extra in [&[][..], &["--max-lint-nodes", "20000"][..]] {
        for mode in ["--diff", "--fix"] {
            let (serial, parallel) = (linked(), linked());
            let args = |jobs| [&[mode, "-j", jobs], extra, &names[..]].concat();
            let one = fy(serial.path(), &args("1"));
            let many = fy(parallel.path(), &args("4"));
            assert_same((&one, serial.path()), (&many, parallel.path()), mode);
            for name in names {
                assert_eq!(
                    fs::read(serial.path().join(name)).unwrap(),
                    fs::read(parallel.path().join(name)).unwrap(),
                    "{mode} {name}"
                );
            }
            // Only a Unix write goes through the shared inode
            #[cfg(unix)]
            if mode == "--fix" {
                let fixed = body.replace("   \n", "\n");
                for name in ["first.yaml", "second.yaml"] {
                    assert_eq!(
                        fs::read_to_string(parallel.path().join(name)).unwrap(),
                        fixed
                    );
                }
            }
        }
    }
}
