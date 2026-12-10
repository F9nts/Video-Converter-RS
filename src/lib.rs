//! Pure logic for the Video Converter app: option tables, FFmpeg filter
//! graphs and argv construction, output paths, Whisper helper discovery,
//! progress parsing and duration probing. The GTK UI in `main.rs` is a thin
//! layer on top of this; the smoke test in `tests/smoke.rs` checks the same
//! filter graphs and argv against real FFmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

// --- shared option tables ---------------------------------------------------

pub struct Resolution {
    pub label: &'static str,
    pub w: i32,
    pub h: i32,
}

pub static RESOLUTIONS: &[Resolution] = &[
    Resolution {
        label: "1080x1920  9:16 vertical",
        w: 1080,
        h: 1920,
    },
    Resolution {
        label: "1080x1350  4:5 social",
        w: 1080,
        h: 1350,
    },
    Resolution {
        label: "1080x1080  1:1 square",
        w: 1080,
        h: 1080,
    },
    Resolution {
        label: "1440x2560  9:16 hi-res",
        w: 1440,
        h: 2560,
    },
    Resolution {
        label: "1920x1080  16:9 landscape",
        w: 1920,
        h: 1080,
    },
    Resolution {
        label: "2560x1440  16:9 hi-res",
        w: 2560,
        h: 1440,
    },
];

pub static X264_PRESETS: &[&str] = &[
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
    "slow",
    "slower",
    "veryslow",
];

pub static X264_CRFS: &[&str] = &["16", "18", "20", "22", "24", "28"];

pub static AUDIO_BITRATES: &[&str] = &["none (copy)", "128k", "192k", "256k", "320k"];

pub static BACKDROPS: &[&str] = &[
    "blur (blurred fill)",
    "solid (dark fill)",
    "cover (crop to fill)",
    "contain (black bars)",
];

pub static VIDEO_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg", "wmv",
];

// --- settings ---------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Settings {
    pub resolution: usize,
    pub preset: String,
    pub crf: String,
    pub audio: String,
    pub backdrop: usize,
    pub blur_sigma: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            resolution: 0,
            preset: "medium".to_string(),
            crf: "18".to_string(),
            audio: "192k".to_string(),
            backdrop: 0,
            blur_sigma: 30,
        }
    }
}

impl Settings {
    /// "WxH" of the chosen resolution.
    pub fn size(&self) -> String {
        let r = &RESOLUTIONS[self.resolution];
        format!("{}x{}", r.w, r.h)
    }

    /// First word of the backdrop label: blur / solid / cover / contain.
    pub fn backdrop_name(&self) -> &str {
        BACKDROPS[self.backdrop].split(' ').next().unwrap_or("blur")
    }

    pub fn width(&self) -> i32 {
        RESOLUTIONS[self.resolution].w
    }

    pub fn height(&self) -> i32 {
        RESOLUTIONS[self.resolution].h
    }

    pub fn audio_is_copy(&self) -> bool {
        self.audio.starts_with("none")
    }
}

// --- filter graphs ------------------------------------------------------------

/// Build the FFmpeg `-filter_complex` graph for a WxH output.
/// Backdrop: "blur", "solid", "cover" or "contain"; sigma: blur strength.
pub fn build_filter(w: i32, h: i32, backdrop: &str, sigma: i32) -> String {
    let fg = format!("[0:v]scale={w}:-2:force_original_aspect_ratio=decrease[fg]");

    match backdrop {
        "blur" => {
            let bg = format!(
                "[0:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},gblur=sigma={sigma}[bg]"
            );
            format!("{bg};{fg};[bg][fg]overlay=(W-w)/2:(H-h)/2")
        }
        "solid" => {
            let bg = format!(
                "[0:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},eq=brightness=-0.25:saturation=0.4[bg]"
            );
            format!("{bg};{fg};[bg][fg]overlay=(W-w)/2:(H-h)/2")
        }
        "cover" => format!(
            "[0:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}[v]"
        ),
        // contain
        _ => format!(
            "[0:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black[v]"
        ),
    }
}

// --- ffmpeg argv --------------------------------------------------------------

fn os_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Full FFmpeg argv (without the leading program name) for src -> dst.
pub fn ffmpeg_command(src: &Path, dst: &Path, settings: &Settings) -> Vec<String> {
    let backdrop = settings.backdrop_name();
    let vf = build_filter(
        settings.width(),
        settings.height(),
        backdrop,
        settings.blur_sigma,
    );
    let needs_map = backdrop == "cover" || backdrop == "contain";

    let mut cmd: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        os_str(src),
        "-filter_complex".into(),
        vf,
    ];
    if needs_map {
        cmd.push("-map".into());
        cmd.push("[v]".into());
        cmd.push("-map".into());
        cmd.push("0:a?".into());
    }
    cmd.push("-c:v".into());
    cmd.push("libx264".into());
    cmd.push("-preset".into());
    cmd.push(settings.preset.clone());
    cmd.push("-crf".into());
    cmd.push(settings.crf.clone());
    if settings.audio_is_copy() {
        cmd.push("-c:a".into());
        cmd.push("copy".into());
    } else {
        cmd.push("-c:a".into());
        cmd.push("aac".into());
        cmd.push("-b:a".into());
        cmd.push(settings.audio.clone());
    }
    cmd.push("-movflags".into());
    cmd.push("+faststart".into());
    cmd.push(os_str(dst));
    cmd
}

/// `<name>_vertical.mp4` inside `out_dir`.
pub fn output_path_for(src: &Path, out_dir: &Path) -> PathBuf {
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    out_dir.join(format!("{stem}_vertical.mp4"))
}

/// `<name>_vertical.srt` next to `<name>_vertical.mp4`.
pub fn srt_path_for(out_path: &Path) -> PathBuf {
    let stem = out_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let dir = out_path.parent().map(Path::to_path_buf).unwrap_or_default();
    dir.join(format!("{stem}.srt"))
}

// --- whisper helper discovery ---------------------------------------------------

fn env_or(name: &str, fallback: String) -> String {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v,
        _ => fallback,
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn projects_dir() -> PathBuf {
    PathBuf::from(env_or(
        "VIDEO_CONVERTER_OUTPUT_DIR",
        home_dir().join("Projects").to_string_lossy().into_owned(),
    ))
}

pub fn find_executable(name: &str) -> Option<PathBuf> {
    // An explicit path (contains a separator) is checked directly.
    let p = Path::new(name);
    if p.components().count() > 1 {
        return if p.exists() {
            Some(p.to_path_buf())
        } else {
            None
        };
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The interpreter that runs whisper_srt.py: `$VIDEO_CONVERTER_WHISPER_PYTHON`,
/// then ~/whisper-env/bin/python{,3}, then python3/python on PATH.
pub fn whisper_python() -> PathBuf {
    if let Ok(env) = std::env::var("VIDEO_CONVERTER_WHISPER_PYTHON") {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }

    let home = home_dir();
    let candidates = [
        home.join("whisper-env/bin/python"),
        home.join("whisper-env/bin/python3"),
    ];
    for c in &candidates {
        if c.exists() {
            return c.clone();
        }
    }
    for name in ["python3", "python"] {
        if let Some(found) = find_executable(name) {
            return found;
        }
    }
    candidates[0].clone()
}

/// The whisper_srt.py helper: `$VIDEO_CONVERTER_WHISPER_SCRIPT`, then
/// `whisper_srt.py` next to the executable, then `~/whisper_srt.py`, then
/// the source checkout's copy. Returns the first existing match, or the
/// first candidate if none exist.
pub fn whisper_script() -> PathBuf {
    if let Ok(env) = std::env::var("VIDEO_CONVERTER_WHISPER_SCRIPT") {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }

    let bin_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let mut candidates = vec![
        bin_dir.join("whisper_srt.py"),
        home_dir().join("whisper_srt.py"),
    ];
    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        candidates.push(PathBuf::from(manifest).join("whisper_srt.py"));
    }
    for c in &candidates {
        if c.exists() {
            return c.clone();
        }
    }
    candidates[0].clone()
}

pub fn whisper_model() -> String {
    env_or(
        "VIDEO_CONVERTER_WHISPER_MODEL",
        home_dir()
            .join("models/faster-whisper-medium")
            .to_string_lossy()
            .into_owned(),
    )
}

/// Arguments passed to whisper_srt.py: `IN.mp4 OUT.srt --model MODEL`.
pub fn whisper_command(video: &Path, srt: &Path) -> Vec<String> {
    vec![
        os_str(video),
        os_str(srt),
        "--model".into(),
        whisper_model(),
    ]
}

// --- probing & progress ---------------------------------------------------------

/// Duration of `path` in seconds, or 0.0 if ffprobe can't say.
pub fn probe_duration(path: &Path) -> f64 {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<f64>()
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Parse `time=HH:MM:SS.xx` from an FFmpeg progress line into seconds.
pub fn parse_ffmpeg_time(line: &str) -> Option<f64> {
    let pos = line.find("time=")?;
    let rest = &line[pos + 5..];
    let token: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    let mut parts = token.splitn(3, ':');
    let h: u64 = parts.next()?.parse().ok()?;
    let m: u64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some((h * 3600 + m * 60) as f64 + s)
}

/// Clamp a progress fraction into 0..=100 like the original percentage bar.
pub fn progress_percent(t_seconds: f64, duration: f64) -> i32 {
    if duration <= 0.0 {
        return 0;
    }
    let pct = (t_seconds / duration * 100.0) as i32;
    pct.clamp(0, 100)
}

// --- unit tests ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_blur_exact_literal() {
        let vf = build_filter(1080, 1920, "blur", 30);
        let expected = concat!(
            "[0:v]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,gblur=sigma=30[bg];",
            "[0:v]scale=1080:-2:force_original_aspect_ratio=decrease[fg];",
            "[bg][fg]overlay=(W-w)/2:(H-h)/2",
        );
        assert_eq!(vf, expected);
    }

    #[test]
    fn filter_solid_exact() {
        let vf = build_filter(1080, 1920, "solid", 30);
        let expected = concat!(
            "[0:v]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,eq=brightness=-0.25:saturation=0.4[bg];",
            "[0:v]scale=1080:-2:force_original_aspect_ratio=decrease[fg];",
            "[bg][fg]overlay=(W-w)/2:(H-h)/2",
        );
        assert_eq!(vf, expected);
    }

    #[test]
    fn filter_cover_exact() {
        let vf = build_filter(1080, 1920, "cover", 30);
        assert_eq!(
            vf,
            "[0:v]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920[v]"
        );
    }

    #[test]
    fn filter_contain_exact() {
        let vf = build_filter(1080, 1920, "contain", 30);
        assert_eq!(
            vf,
            "[0:v]scale=1080:1920:force_original_aspect_ratio=decrease,pad=1080:1920:(ow-iw)/2:(oh-ih)/2:black[v]"
        );
    }

    #[test]
    fn filter_sigma_and_dims() {
        let vf = build_filter(1440, 2560, "blur", 45);
        assert!(vf.contains("scale=1440:2560"), "{vf}");
        assert!(vf.contains("crop=1440:2560"), "{vf}");
        assert!(vf.contains("gblur=sigma=45"), "{vf}");
        assert!(vf.contains("scale=1440:-2"), "{vf}");
    }

    #[test]
    fn ffmpeg_command_blur_shape() {
        let s = Settings::default();
        let cmd = ffmpeg_command(Path::new("in.mp4"), Path::new("out.mp4"), &s);
        let joined = cmd.join(" ");
        assert!(
            joined.starts_with("-hide_banner -nostdin -y -i in.mp4 -filter_complex "),
            "{joined}"
        );
        assert!(!joined.contains("-map"), "{joined}"); // blur relies on automatic mapping
        for part in [
            "-c:v libx264",
            "-preset medium",
            "-crf 18",
            "-c:a aac",
            "-b:a 192k",
            "-movflags +faststart",
            "out.mp4",
        ] {
            assert!(joined.contains(part), "missing {part} in {joined}");
        }
        // blur output size comes from the filter; resolution 0 = 1080x1920
        let vf_pos = cmd.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(
            cmd[vf_pos + 1].contains("scale=1080:1920"),
            "{}",
            cmd[vf_pos + 1]
        );
    }

    #[test]
    fn ffmpeg_command_cover_mapping_and_audio() {
        let s = Settings {
            backdrop: BACKDROPS
                .iter()
                .position(|b| b.starts_with("cover"))
                .unwrap(),
            audio: "none (copy)".to_string(),
            resolution: 4, // 1920x1080
            ..Default::default()
        };
        let cmd = ffmpeg_command(Path::new("a.mkv"), Path::new("b.mp4"), &s);
        let joined = cmd.join(" ");
        assert!(joined.contains("-map [v] -map 0:a?"), "{joined}");
        assert!(joined.contains("-c:a copy"), "{joined}");
        assert!(!joined.contains("-c:a aac"), "{joined}");
        let vf_pos = cmd.iter().position(|a| a == "-filter_complex").unwrap();
        assert!(
            cmd[vf_pos + 1].contains("scale=1920:1080"),
            "{}",
            cmd[vf_pos + 1]
        );
    }

    #[test]
    fn output_paths() {
        let out = output_path_for(Path::new("/tmp/clip.mp4"), Path::new("/home/u/Projects"));
        assert_eq!(out, PathBuf::from("/home/u/Projects/clip_vertical.mp4"));
        let out = output_path_for(Path::new("/tmp/my.clip.mp4"), Path::new("/x"));
        assert_eq!(out, PathBuf::from("/x/my.clip_vertical.mp4"));
        let srt = srt_path_for(Path::new("/x/clip_vertical.mp4"));
        assert_eq!(srt, PathBuf::from("/x/clip_vertical.srt"));
    }

    #[test]
    fn backdrop_names() {
        let mut s = Settings::default();
        for (i, name) in ["blur", "solid", "cover", "contain"].iter().enumerate() {
            s.backdrop = i;
            assert_eq!(&s.backdrop_name(), name);
        }
    }

    #[test]
    fn parse_time_lines() {
        assert_eq!(
            parse_ffmpeg_time("frame=  100 time=00:00:01.50 speed=1x"),
            Some(1.5)
        );
        assert_eq!(parse_ffmpeg_time("time=01:02:03.50"), Some(3723.5));
        assert_eq!(parse_ffmpeg_time("time=00:00:00.00"), Some(0.0));
        assert_eq!(parse_ffmpeg_time("no time here"), None);
        assert_eq!(progress_percent(5.0, 10.0), 50);
        assert_eq!(progress_percent(99.0, 10.0), 100);
        assert_eq!(progress_percent(1.0, 0.0), 0);
    }

    #[test]
    fn whisper_args_shape() {
        std::env::set_var("VIDEO_CONVERTER_WHISPER_MODEL", "/models/medium");
        let args = whisper_command(Path::new("in.mp4"), Path::new("out.srt"));
        assert_eq!(args, vec!["in.mp4", "out.srt", "--model", "/models/medium"]);
        std::env::remove_var("VIDEO_CONVERTER_WHISPER_MODEL");
    }
}
