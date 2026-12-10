//! Headless smoke test: builds the same filter graphs and FFmpeg argv as the
//! real UI, runs a 2s synthetic video through it, and checks the output dims.
//!
//! Needs `ffmpeg` and `ffprobe` on PATH. Run: `cargo test --test smoke`.

use std::path::{Path, PathBuf};
use std::process::Command;

use video_converter::build_filter;

fn run(program: &str, args: &[String]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err
            .chars()
            .rev()
            .take(400)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("{program} failed: {tail}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir();
    dir.join(name)
}

fn s(v: &str) -> String {
    v.to_string()
}

#[test]
fn smoke_all_backdrops_1080x1920() {
    let src = temp_path("vv_src.mp4");
    let src_str = src.to_string_lossy().into_owned();

    // Make a 640x480 landscape test video with a tone.
    run(
        "ffmpeg",
        &[
            s("-hide_banner"),
            s("-nostdin"),
            s("-y"),
            s("-f"),
            s("lavfi"),
            s("-i"),
            s("testsrc2=size=640x480:rate=30"),
            s("-f"),
            s("lavfi"),
            s("-i"),
            s("sine=frequency=440:sample_rate=44100"),
            s("-t"),
            s("2"),
            s("-c:v"),
            s("libx264"),
            s("-preset"),
            s("ultrafast"),
            s("-c:a"),
            s("aac"),
            s("-shortest"),
            src_str.clone(),
        ],
    )
    .expect("src make failed");

    for b in ["blur", "solid", "cover", "contain"] {
        let dst = temp_path(&format!("vv_{b}.mp4"));
        let dst_str = dst.to_string_lossy().into_owned();
        let vf = build_filter(1080, 1920, b, 30);
        let mut args = vec![
            s("-hide_banner"),
            s("-nostdin"),
            s("-y"),
            s("-i"),
            src_str.clone(),
            s("-filter_complex"),
            vf,
        ];
        if b == "cover" || b == "contain" {
            args.push(s("-map"));
            args.push(s("[v]"));
            args.push(s("-map"));
            args.push(s("0:a?"));
        }
        args.extend([
            s("-c:v"),
            s("libx264"),
            s("-preset"),
            s("ultrafast"),
            s("-crf"),
            s("18"),
            s("-c:a"),
            s("aac"),
            s("-b:a"),
            s("192k"),
            s("-movflags"),
            s("+faststart"),
            dst_str.clone(),
        ]);
        run("ffmpeg", &args).unwrap_or_else(|e| panic!("{b} FAILED: {e}"));

        // Verify dimensions.
        let probe = run(
            "ffprobe",
            &[
                s("-v"),
                s("error"),
                s("-select_streams"),
                s("v:0"),
                s("-show_entries"),
                s("stream=width,height"),
                s("-of"),
                s("csv=p=0"),
                dst_str,
            ],
        )
        .expect("ffprobe failed");
        let dims = probe.trim();
        println!("{b} -> {dims}");
        assert_eq!(dims, "1080,1920", "bad dims for {b}");
    }

    // Cleanup.
    let _ = std::fs::remove_file(Path::new(&src));
    for b in ["blur", "solid", "cover", "contain"] {
        let _ = std::fs::remove_file(temp_path(&format!("vv_{b}.mp4")));
    }
}

#[test]
fn smoke_audio_copy_all_backdrops() {
    use video_converter::{ffmpeg_command, Settings, BACKDROPS};

    let src = temp_path("vv_copy_src.mp4");
    let src_str = src.to_string_lossy().into_owned();
    run(
        "ffmpeg",
        &[
            s("-hide_banner"),
            s("-nostdin"),
            s("-y"),
            s("-f"),
            s("lavfi"),
            s("-i"),
            s("testsrc2=size=640x480:rate=30"),
            s("-f"),
            s("lavfi"),
            s("-i"),
            s("sine=frequency=440"),
            s("-t"),
            s("1"),
            s("-c:v"),
            s("libx264"),
            s("-preset"),
            s("ultrafast"),
            s("-c:a"),
            s("aac"),
            s("-shortest"),
            src_str,
        ],
    )
    .expect("src make failed");

    for name in ["blur", "solid", "cover", "contain"] {
        let backdrop = BACKDROPS.iter().position(|b| b.starts_with(name)).unwrap();
        let settings = Settings {
            backdrop,
            audio: "none (copy)".to_string(),
            ..Default::default()
        };
        let dst = temp_path(&format!("vv_copy_{name}.mp4"));
        let args = ffmpeg_command(&src, &dst, &settings);
        run("ffmpeg", &args).unwrap_or_else(|e| panic!("{name} FAILED: {e}"));

        let probe = run(
            "ffprobe",
            &[
                s("-v"),
                s("error"),
                s("-select_streams"),
                s("v:0"),
                s("-show_entries"),
                s("stream=width,height"),
                s("-of"),
                s("csv=p=0"),
                dst.to_string_lossy().into_owned(),
            ],
        )
        .expect("ffprobe failed");
        assert_eq!(probe.trim(), "1080,1920", "bad dims for {name}");
        let _ = std::fs::remove_file(dst);
    }
    let _ = std::fs::remove_file(src);
}
