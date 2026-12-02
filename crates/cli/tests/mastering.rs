use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Workspace(PathBuf);
impl Workspace {
    fn new(case: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("qualix-{case}-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        Self(folder)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_qualix"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
    fn encode(&self, name: &str, w: &str, h: &str, quant: &str) -> String {
        let out = self.run(&[
            "encode-raw",
            "source",
            name,
            w,
            h,
            "120000/1001",
            "srgb8",
            "2",
            quant,
            "fast",
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    fn path(&self, p: &str) -> PathBuf {
        self.0.join(Path::new(p))
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn picks_smallest_eligible_clip_and_checks_large_staged_copy() {
    let work = Workspace::new("master-choice");
    let mut state = 921_u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 24) as u8
    };
    let (mut input, mut expected) = (Vec::new(), Vec::new());
    for _ in 0..321 * 197 {
        let offset = i16::from(next() % 3) - 1;
        for _ in 0..3 {
            let base = 64 + 16 * (next() % 10);
            input.push((i16::from(base) + offset) as u8);
            expected.push(base);
        }
        let alpha = next();
        input.push(alpha);
        expected.push(alpha);
    }
    fs::write(work.path("source"), input.repeat(3)).unwrap();
    let report = work.encode("auto", "321", "197", "perceptual");
    let bytes = fs::read(work.path("auto")).unwrap();
    assert!(bytes.len() > 65536);
    assert_eq!(&bytes[6..8], &[1, 2]);
    assert!(report.contains("\"verified_frames\":3"));
    for q in ["0", "1", "2", "3", "4"] {
        work.encode(q, "321", "197", q);
        let other = fs::read(work.path(q)).unwrap();
        assert!(bytes.len() <= other.len());
        if q == "2" {
            assert_eq!(bytes, other);
        }
    }
    let decoded = work.run(&["decode", "auto", "-"]);
    assert!(decoded.status.success());
    assert_eq!(decoded.stdout, expected.repeat(3));
}

#[test]
fn dark_rejection_size_ties_and_atomic_output() {
    let work = Workspace::new("master-fallback");
    for (name, level) in [("dark", 5), ("tie", 128)] {
        fs::write(work.path("source"), [level, level, level, 255].repeat(5)).unwrap();
        let report = work.encode(name, "5", "1", "perceptual");
        assert_eq!(fs::read(work.path(name)).unwrap()[7], 0);
        assert!(report.contains(if name == "dark" {
            "dark_frame_bias"
        } else {
            "\"selected_q\":0"
        }));
    }
    let original = fs::read(work.path("dark")).unwrap();
    assert!(
        !work
            .run(&[
                "encode-raw",
                "source",
                "dark",
                "5",
                "1",
                "24",
                "srgb8",
                "2",
                "perceptual"
            ])
            .status
            .success()
    );
    assert_eq!(fs::read(work.path("dark")).unwrap(), original);
    fs::write(work.path("source"), [2, 3, 4]).unwrap();
    assert!(
        !work
            .run(&[
                "encode-raw",
                "source",
                "broken",
                "5",
                "1",
                "24",
                "srgb8",
                "2",
                "perceptual"
            ])
            .status
            .success()
    );
    assert!(!work.path("broken").exists());
    assert!(!fs::read_dir(&work.0).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".partial")
    }));
}

#[test]
fn target_rates_work_through_raw_and_media_and_fail_atomically() {
    let work = Workspace::new("rate-cli");
    let pixels = [13, 49, 201, 127].repeat(5 * 7 * 6);
    fs::write(work.path("src.raw"), &pixels).unwrap();
    let raw = [
        "encode-raw",
        "src.raw",
        "default.qlx",
        "5",
        "7",
        "24000/1001",
        "srgb8",
    ];
    assert!(work.run(&raw).status.success());
    assert_eq!(fs::read(work.path("default.qlx")).unwrap()[7], 0);
    assert_eq!(work.run(&["decode", "default.qlx", "-"]).stdout, pixels);
    let cbr = work.run(&[
        "encode",
        "default.qlx",
        "cbr.qlx",
        "--cbr",
        "0.024Mbps",
        "--key-interval",
        "4",
    ]);
    assert!(
        cbr.status.success(),
        "{}",
        String::from_utf8_lossy(&cbr.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&cbr.stdout).unwrap();
    assert_eq!(report["target_bps"], 24_000);
    assert_eq!(report["bytes"], 750);
    assert_eq!(report["exact_frames"], 6);
    let vbr = work.run(&[
        "encode-raw",
        "src.raw",
        "vbr.qlx",
        "5",
        "7",
        "24000/1001",
        "srgb8",
        "4",
        "--vbr",
        "24kbps",
        "--profile",
        "playback",
    ]);
    assert!(vbr.status.success());
    assert_eq!(work.run(&["decode", "vbr.qlx", "-"]).stdout, pixels);
    let base = [
        "encode-raw",
        "src.raw",
        "failed.qlx",
        "5",
        "7",
        "24000/1001",
        "srgb8",
    ];
    for suffix in [
        &["--cbr", "1"][..],
        &["--cbr", "24k", "--vbr", "1M"],
        &["--quality", "0", "--cbr", "24k"],
        &["4", "2", "--vbr", "2M"],
        &["--vbr", "0"],
        &["--vbr", "-1"],
        &["--cbr", "1.5"],
        &["--vbr", "1.2.3M"],
        &["--cbr"],
    ] {
        assert!(
            !work
                .run(&[base.as_slice(), suffix].concat())
                .status
                .success(),
            "{suffix:?}"
        );
        assert!(!work.path("failed.qlx").exists());
    }
    let mut retired = fs::read(work.path("cbr.qlx")).unwrap();
    retired[3] = 3;
    fs::write(work.path("old.qlx"), retired).unwrap();
    assert!(
        !work
            .run(&["encode", "old.qlx", "failed.qlx", "--cbr", "24k"])
            .status
            .success()
    );
    assert!(!work.path("failed.qlx").exists());
}
