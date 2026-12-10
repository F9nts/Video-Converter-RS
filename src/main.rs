//! Video Converter — GTK 4 + Rust.
//!
//! Converts a clip to vertical video with FFmpeg, then (optionally) adds
//! subtitles with Whisper via the `whisper_srt.py` helper (not converted;
//! it stays a Python script).

use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, DropDown, FileDialog, FileFilter, Grid,
    Label, Orientation, ProgressBar, ScrolledWindow, SpinButton, TextView,
};

use video_converter::*;

const APP_ID: &str = "org.local.VideoConverter";
const WINDOW_TITLE: &str = "Video Converter";

// --- app state ---------------------------------------------------------------

type SharedChild = Arc<Mutex<Child>>;
type AppState = Rc<RefCell<State>>;

#[derive(Clone)]
struct Widgets {
    src_label: Label,
    out_label: Label,
    res_drop: DropDown,
    preset_drop: DropDown,
    crf_drop: DropDown,
    audio_drop: DropDown,
    back_drop: DropDown,
    sigma_spin: SpinButton,
    preview: Label,
    status: Label,
    pbar: ProgressBar,
    log_view: TextView,
    convert_btn: Button,
    subs_btn: Button,
    cancel_btn: Button,
    retry_btn: Button,
}

struct State {
    src_path: Option<PathBuf>,
    out_path: Option<PathBuf>,
    out_dir: PathBuf,
    busy: bool,
    is_whisper: bool,
    indeterminate: bool,
    duration: f64,
    settings: Settings,
    pending_srt: Option<PathBuf>,
    child: Option<SharedChild>,
    pulse_source: Option<glib::SourceId>,
    widgets: Widgets,
}

enum ProcMsg {
    Line(String),
    Finished { ok: bool, code: i32 },
    SpawnError(String),
}

// --- small helpers -------------------------------------------------------------

fn os_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn set_status(state: &AppState, text: &str) {
    let label = state.borrow().widgets.status.clone();
    label.set_text(text);
}

fn log(state: &AppState, text: &str) {
    let view = state.borrow().widgets.log_view.clone();
    let buffer = view.buffer();
    let mut end = buffer.end_iter();
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    buffer.insert(&mut end, text);
    buffer.insert(&mut end, "\n");
    // Keep the newest output in view.
    let mark = buffer.create_mark(None, &end, false);
    view.scroll_mark_onscreen(&mark);
    buffer.delete_mark(&mark);
}

fn selected_index(dd: &DropDown, len: usize) -> usize {
    let sel = dd.selected() as usize;
    if len == 0 {
        0
    } else {
        sel.min(len - 1)
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn open_dir(path: &Path) {
    let target = if path.exists() {
        path.to_path_buf()
    } else {
        home_dir()
    };
    let uri = gio::File::for_path(&target).uri();
    if let Err(e) =
        gio::AppInfo::launch_default_for_uri(uri.as_str(), None::<&gio::AppLaunchContext>)
    {
        eprintln!("could not open {}: {e}", target.display());
    }
}

// --- progress bar ----------------------------------------------------------------

fn set_busy(state: &AppState, busy: bool) {
    let (pbar, convert, subs, cancel, src_ready, subs_ready) = {
        let s = state.borrow();
        let src_ready = s.src_path.is_some();
        let subs_ready = s.out_path.as_ref().map(|p| p.exists()).unwrap_or(false);
        (
            s.widgets.pbar.clone(),
            s.widgets.convert_btn.clone(),
            s.widgets.subs_btn.clone(),
            s.widgets.cancel_btn.clone(),
            src_ready,
            subs_ready,
        )
    };

    state.borrow_mut().busy = busy;
    convert.set_sensitive(!busy && src_ready);
    subs.set_sensitive(!busy && subs_ready);
    cancel.set_sensitive(busy);

    if busy {
        start_pulse(state);
        let mut s = state.borrow_mut();
        if s.duration > 0.0 && !s.is_whisper {
            s.indeterminate = false;
            pbar.set_fraction(0.0);
        } else {
            s.indeterminate = true;
        }
    } else {
        stop_pulse(state);
        state.borrow_mut().indeterminate = false;
        pbar.set_fraction(0.0);
    }
}

fn start_pulse(state: &AppState) {
    stop_pulse(state);
    let s = state.clone();
    let id = glib::timeout_add_local(Duration::from_millis(120), move || {
        let borrowed = s.borrow();
        if borrowed.busy && borrowed.indeterminate {
            borrowed.widgets.pbar.pulse();
        }
        glib::ControlFlow::Continue
    });
    state.borrow_mut().pulse_source = Some(id);
}

fn stop_pulse(state: &AppState) {
    let id = state.borrow_mut().pulse_source.take();
    if let Some(id) = id {
        id.remove();
    }
}

// --- settings -------------------------------------------------------------------

fn on_setting_changed(state: &AppState) {
    let w = state.borrow().widgets.clone();

    let resolution = selected_index(&w.res_drop, RESOLUTIONS.len());
    let preset = X264_PRESETS[selected_index(&w.preset_drop, X264_PRESETS.len())].to_string();
    let crf = X264_CRFS[selected_index(&w.crf_drop, X264_CRFS.len())].to_string();
    let audio = AUDIO_BITRATES[selected_index(&w.audio_drop, AUDIO_BITRATES.len())].to_string();
    let backdrop = selected_index(&w.back_drop, BACKDROPS.len());
    let blur_sigma = w.sigma_spin.value() as i32;

    {
        let mut s = state.borrow_mut();
        s.settings.resolution = resolution;
        s.settings.preset = preset;
        s.settings.crf = crf;
        s.settings.audio = audio;
        s.settings.backdrop = backdrop;
        s.settings.blur_sigma = blur_sigma;
    }
    sync_backdrop_widgets(state);
    update_preview(state);
}

fn sync_backdrop_widgets(state: &AppState) {
    let s = state.borrow();
    let is_blur = s.settings.backdrop_name() == "blur";
    s.widgets.sigma_spin.set_sensitive(is_blur);
    s.widgets.sigma_spin.set_visible(is_blur);
}

fn update_preview(state: &AppState) {
    let s = state.borrow();
    let st = &s.settings;
    let audio = if st.audio_is_copy() {
        "copy source audio".to_string()
    } else {
        format!("AAC {}", st.audio)
    };
    let backdrop_label = BACKDROPS[st.backdrop];
    let text = format!(
        "{}  •  libx264 preset {}, crf {}  •  {}  •  {}",
        st.size(),
        st.preset,
        st.crf,
        audio,
        backdrop_label
    );
    s.widgets.preview.set_text(&text);
}

// --- output streaming ------------------------------------------------------------

fn forward_stream<R>(mut reader: R, tx: Sender<ProcMsg>)
where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut pending = String::new();
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    for ch in chunk.chars() {
                        if ch == '\n' || ch == '\r' {
                            let line = pending.trim().to_string();
                            pending.clear();
                            if !line.is_empty() {
                                let _ = tx.send(ProcMsg::Line(line));
                            }
                        } else {
                            pending.push(ch);
                        }
                    }
                }
                Err(_) => break,
            }
        }
        let line = pending.trim().to_string();
        if !line.is_empty() {
            let _ = tx.send(ProcMsg::Line(line));
        }
    });
}

fn run_process(state: &AppState, program: &str, args: &[String]) {
    let (tx, rx) = mpsc::channel::<ProcMsg>();

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let spawned = command.spawn();
    match spawned {
        Ok(mut child) => {
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let shared: SharedChild = Arc::new(Mutex::new(child));
            state.borrow_mut().child = Some(shared.clone());

            if let Some(out) = stdout {
                forward_stream(out, tx.clone());
            }
            if let Some(err) = stderr {
                forward_stream(err, tx.clone());
            }

            let waiter_child = shared;
            let wait_tx = tx.clone();
            std::thread::spawn(move || loop {
                let poll = match waiter_child.lock() {
                    Ok(mut c) => c.try_wait(),
                    Err(_) => {
                        let _ = wait_tx.send(ProcMsg::Finished {
                            ok: false,
                            code: -1,
                        });
                        break;
                    }
                };
                match poll {
                    Ok(Some(status)) => {
                        let _ = wait_tx.send(ProcMsg::Finished {
                            ok: status.success(),
                            code: status.code().unwrap_or(-1),
                        });
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => {
                        let _ = wait_tx.send(ProcMsg::SpawnError(e.to_string()));
                        let _ = wait_tx.send(ProcMsg::Finished {
                            ok: false,
                            code: -1,
                        });
                        break;
                    }
                }
            });
        }
        Err(e) => {
            let _ = tx.send(ProcMsg::SpawnError(format!("could not run {program}: {e}")));
            let _ = tx.send(ProcMsg::Finished {
                ok: false,
                code: -1,
            });
        }
    }
    drop(tx);

    let poll_state = state.clone();
    glib::timeout_add_local(Duration::from_millis(50), move || {
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(ProcMsg::Line(line)) => read_proc_output(&poll_state, &line),
                Ok(ProcMsg::SpawnError(msg)) => log(&poll_state, &msg),
                Ok(ProcMsg::Finished { ok, code }) => {
                    proc_finished(&poll_state, ok, code);
                    done = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !done {
                        proc_finished(&poll_state, false, -1);
                        done = true;
                    }
                    break;
                }
            }
        }
        if done {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

fn read_proc_output(state: &AppState, raw: &str) {
    let line = raw.trim();
    if line.is_empty() {
        return;
    }

    let (is_whisper, duration, pbar) = {
        let s = state.borrow();
        (s.is_whisper, s.duration, s.widgets.pbar.clone())
    };

    if !is_whisper && line.contains("time=") && duration > 0.0 {
        if let Some(t) = parse_ffmpeg_time(line) {
            let frac = (t / duration).clamp(0.0, 1.0);
            pbar.set_fraction(frac);
        }
    }
    log(state, line);
}

fn proc_finished(state: &AppState, ok: bool, code: i32) {
    let was_whisper = state.borrow().is_whisper;
    state.borrow_mut().child = None;
    set_busy(state, false);

    if ok && !was_whisper {
        let out_path = state.borrow().out_path.clone().unwrap_or_default();
        let pbar = state.borrow().widgets.pbar.clone();
        set_status(state, &format!("Done:\n{}", out_path.display()));
        state
            .borrow()
            .widgets
            .subs_btn
            .set_sensitive(!state.borrow().busy && out_path.exists());
        pbar.set_fraction(1.0);
        log(state, &format!("wrote {}", out_path.display()));
    } else if ok && was_whisper {
        let srt = state.borrow().pending_srt.clone().unwrap_or_default();
        set_status(state, &format!("Subtitles:\n{}", srt.display()));
        log(state, &format!("wrote {}", srt.display()));
    } else {
        set_status(
            state,
            if was_whisper {
                "Transcription failed."
            } else {
                "Conversion failed."
            },
        );
        log(state, &format!("failed (exit {code})"));
    }
}

// --- pipeline ---------------------------------------------------------------------

fn on_convert(state: &AppState) {
    if state.borrow().busy {
        return;
    }
    let src = match state.borrow().src_path.clone() {
        Some(p) => p,
        None => return,
    };

    let (out_dir, settings) = {
        let s = state.borrow();
        (s.out_dir.clone(), s.settings.clone())
    };

    let _ = std::fs::create_dir_all(&out_dir);
    let out_path = output_path_for(&src, &out_dir);
    state.borrow_mut().out_path = Some(out_path.clone());

    let args = ffmpeg_command(&src, &out_path, &settings);
    log(state, &format!("$ ffmpeg {}", args.join(" ")));
    set_status(state, "Converting…");
    state.borrow_mut().is_whisper = false;
    set_busy(state, true);
    run_process(state, "ffmpeg", &args);
}

fn on_subtitles(state: &AppState) {
    if state.borrow().busy {
        return;
    }
    let out_path = match state.borrow().out_path.clone() {
        Some(p) => p,
        None => return,
    };
    if !out_path.exists() {
        set_status(state, "Convert first — the video isn't there.");
        return;
    }

    let python = whisper_python();
    if !python.exists() {
        set_status(
            state,
            &format!("Whisper venv not found at {}", python.display()),
        );
        log(state, &format!("error: {} missing", python.display()));
        return;
    }

    let srt = srt_path_for(&out_path);
    state.borrow_mut().pending_srt = Some(srt.clone());

    let script = whisper_script();
    let mut args = vec![os_str(&script)];
    args.extend(whisper_command(&out_path, &srt));

    let mut log_line = vec![os_str(&python), os_str(&script)];
    log_line.extend(whisper_command(&out_path, &srt));
    log(state, &format!("$ {}", log_line.join(" ")));

    set_status(state, "Transcribing on GPU…");
    state.borrow_mut().is_whisper = true;
    set_busy(state, true);
    run_process(state, &os_str(&python), &args);
}

fn on_cancel(state: &AppState) {
    let child = state.borrow().child.clone();
    if let Some(child) = child {
        if let Ok(mut c) = child.lock() {
            let _ = c.kill();
        }
    }
    set_busy(state, false);
}

// --- file picking --------------------------------------------------------------------

fn choose_input_path(state: &AppState, path: PathBuf) {
    let (out_dir, busy) = {
        let s = state.borrow();
        (s.out_dir.clone(), s.busy)
    };
    let out_path = output_path_for(&path, &out_dir);
    let duration = probe_duration(&path);

    let w = state.borrow().widgets.clone();
    w.src_label.set_text(&os_str(&path));
    w.convert_btn.set_sensitive(!busy);
    w.subs_btn.set_sensitive(false);
    w.retry_btn.set_sensitive(true);
    w.status
        .set_text(&format!("Will write:\n{}", out_path.display()));

    let summary = format!("input: {}  ({duration:.1}s)", path.display());
    {
        let mut s = state.borrow_mut();
        s.src_path = Some(path);
        s.out_path = Some(out_path);
        s.duration = duration;
    }
    log(state, &summary);
}

fn on_choose_input(state: &AppState, window: &ApplicationWindow) {
    let dialog = FileDialog::new();
    dialog.set_title("Choose a video");
    dialog.set_modal(true);

    let video_filter = FileFilter::new();
    video_filter.set_name(Some("Video files"));
    for e in VIDEO_EXTS {
        video_filter.add_suffix(e);
    }
    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All files"));
    all_filter.add_pattern("*");

    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&video_filter);
    filters.append(&all_filter);
    dialog.set_filters(Some(&filters));
    dialog.set_default_filter(Some(&video_filter));

    let start_dir = {
        let s = state.borrow();
        match &s.src_path {
            Some(src) => src.parent().map(Path::to_path_buf),
            None => {
                if s.out_dir.exists() {
                    Some(s.out_dir.clone())
                } else {
                    None
                }
            }
        }
    };
    if let Some(dir) = start_dir {
        dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
    }

    let st = state.clone();
    dialog.open(Some(window), None::<&gio::Cancellable>, move |result| {
        if let Ok(file) = result {
            if let Some(path) = file.path() {
                choose_input_path(&st, path);
            }
        }
    });
}

fn on_choose_dir(state: &AppState, window: &ApplicationWindow) {
    let dialog = FileDialog::new();
    dialog.set_title("Choose an output folder");
    dialog.set_modal(true);

    let current = state.borrow().out_dir.clone();
    if current.exists() {
        dialog.set_initial_folder(Some(&gio::File::for_path(current)));
    }

    let st = state.clone();
    dialog.select_folder(Some(window), None::<&gio::Cancellable>, move |result| {
        if let Ok(file) = result {
            if let Some(dir) = file.path() {
                let w = st.borrow().widgets.clone();
                w.out_label.set_text(&os_str(&dir));
                log(&st, &format!("output dir: {}", dir.display()));

                let src = st.borrow().src_path.clone();
                let out_dir = dir.clone();
                let mut s = st.borrow_mut();
                s.out_dir = dir;
                if let Some(src) = src {
                    let out_path = output_path_for(&src, &out_dir);
                    s.out_path = Some(out_path.clone());
                    // Drop the mutable borrow before calling back in.
                    let status_text = format!("Will write:\n{}", out_path.display());
                    drop(s);
                    w.status.set_text(&status_text);
                }
            }
        }
    });
}

fn on_browse_files(state: &AppState) {
    let target = {
        let s = state.borrow();
        match &s.src_path {
            Some(src) => src.parent().map(Path::to_path_buf).unwrap_or_else(home_dir),
            None => {
                if s.out_dir.exists() {
                    s.out_dir.clone()
                } else {
                    home_dir()
                }
            }
        }
    };
    log(
        state,
        &format!("opening {} in file manager", target.display()),
    );
    open_dir(&target);
}

// --- UI construction ------------------------------------------------------------------

fn mk_drop_down(items: &[String], active: usize) -> DropDown {
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let dd = DropDown::from_strings(&refs);
    dd.set_selected(active as u32);
    dd.set_hexpand(true);
    dd
}

fn connect_drop_down(dd: &DropDown, state: &AppState) {
    let s = state.clone();
    dd.connect_selected_notify(move |_| on_setting_changed(&s));
}

fn spacer() -> GtkBox {
    let b = GtkBox::new(Orientation::Horizontal, 0);
    b.set_hexpand(true);
    b
}

fn build_ui(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title(WINDOW_TITLE)
        .default_width(760)
        .default_height(660)
        .build();

    let root = GtkBox::new(Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);
    window.set_child(Some(&root));

    // --- input file ---
    let src_title = Label::new(Some("Input video"));
    src_title.set_xalign(0.0);
    root.append(&src_title);

    let src_label = Label::new(Some("No file chosen"));
    src_label.set_wrap(true);
    src_label.set_xalign(0.0);
    src_label.add_css_class("dim-label");
    root.append(&src_label);

    let pick_row = GtkBox::new(Orientation::Horizontal, 8);
    let pick_btn = Button::with_label("Choose video");
    let retry_btn = Button::with_label("Retry with this file");
    retry_btn.set_sensitive(false);
    let browse_btn = Button::with_label("Browse in file manager");
    browse_btn.set_tooltip_text(Some(
        "Opens the system file manager here. It cannot hand a selection\n\
         back to this app, so use Choose video to actually select.",
    ));
    pick_row.append(&pick_btn);
    pick_row.append(&retry_btn);
    pick_row.append(&browse_btn);
    pick_row.append(&spacer());
    root.append(&pick_row);

    // --- output dir ---
    let out_title = Label::new(Some("Output folder"));
    out_title.set_xalign(0.0);
    root.append(&out_title);

    let out_dir = projects_dir();
    let out_label = Label::new(Some(&os_str(&out_dir)));
    out_label.set_wrap(true);
    out_label.set_xalign(0.0);
    root.append(&out_label);

    let dir_row = GtkBox::new(Orientation::Horizontal, 8);
    let dir_btn = Button::with_label("Change folder");
    let open_dir_btn = Button::with_label("Open Projects");
    dir_row.append(&dir_btn);
    dir_row.append(&open_dir_btn);
    dir_row.append(&spacer());
    root.append(&dir_row);

    // --- settings grid ---
    let form = Grid::new();
    form.set_column_spacing(12);
    form.set_row_spacing(10);
    form.set_hexpand(true);
    root.append(&form);

    let settings = Settings::default();

    // Resolution
    let res_drop = {
        let items: Vec<String> = RESOLUTIONS.iter().map(|r| r.label.to_string()).collect();
        mk_drop_down(&items, settings.resolution)
    };
    let res_label = Label::new(Some("Resolution"));
    res_label.set_xalign(0.0);
    form.attach(&res_label, 0, 0, 1, 1);
    form.attach(&res_drop, 1, 0, 1, 1);

    // Encoder
    let preset_items: Vec<String> = X264_PRESETS.iter().map(|s| s.to_string()).collect();
    let preset_active = X264_PRESETS
        .iter()
        .position(|p| *p == settings.preset)
        .unwrap_or(0);
    let preset_drop = mk_drop_down(&preset_items, preset_active);
    preset_drop.set_tooltip_text(Some("libx264 speed preset"));

    let crf_items: Vec<String> = X264_CRFS.iter().map(|s| s.to_string()).collect();
    let crf_active = X264_CRFS
        .iter()
        .position(|c| *c == settings.crf)
        .unwrap_or(0);
    let crf_drop = mk_drop_down(&crf_items, crf_active);
    crf_drop.set_tooltip_text(Some("Constant quality. Lower = better, bigger file."));

    let enc_row = GtkBox::new(Orientation::Horizontal, 8);
    enc_row.append(&preset_drop);
    enc_row.append(&crf_drop);
    enc_row.append(&spacer());
    let enc_label = Label::new(Some("Encoder"));
    enc_label.set_xalign(0.0);
    form.attach(&enc_label, 0, 1, 1, 1);
    form.attach(&enc_row, 1, 1, 1, 1);

    // Audio
    let audio_items: Vec<String> = AUDIO_BITRATES.iter().map(|s| s.to_string()).collect();
    let audio_active = AUDIO_BITRATES
        .iter()
        .position(|a| *a == settings.audio)
        .unwrap_or(0);
    let audio_drop = mk_drop_down(&audio_items, audio_active);
    let audio_label = Label::new(Some("Audio"));
    audio_label.set_xalign(0.0);
    form.attach(&audio_label, 0, 2, 1, 1);
    form.attach(&audio_drop, 1, 2, 1, 1);

    // Backdrop
    let back_items: Vec<String> = BACKDROPS.iter().map(|s| s.to_string()).collect();
    let back_drop = mk_drop_down(&back_items, settings.backdrop);
    let sigma_spin = SpinButton::with_range(0.0, 100.0, 2.0);
    sigma_spin.set_value(settings.blur_sigma as f64);
    sigma_spin.set_tooltip_text(Some("Blur strength (0-100)"));
    let sigma_label = Label::new(Some("sigma"));
    let back_row = GtkBox::new(Orientation::Horizontal, 8);
    back_row.append(&back_drop);
    back_row.append(&sigma_label);
    back_row.append(&sigma_spin);
    back_row.append(&spacer());
    let back_label = Label::new(Some("Backdrop"));
    back_label.set_xalign(0.0);
    form.attach(&back_label, 0, 3, 1, 1);
    form.attach(&back_row, 1, 3, 1, 1);

    let preview = Label::new(None);
    preview.set_wrap(true);
    preview.set_xalign(0.0);
    preview.add_css_class("dim-label");
    root.append(&preview);

    // --- actions ---
    let actions = GtkBox::new(Orientation::Horizontal, 8);
    let convert_btn = Button::with_label("1. Convert that shit");
    convert_btn.set_sensitive(false);
    let subs_btn = Button::with_label("2. Add subtitles (.srt)");
    subs_btn.set_sensitive(false);
    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.set_sensitive(false);
    actions.append(&convert_btn);
    actions.append(&subs_btn);
    actions.append(&cancel_btn);
    actions.append(&spacer());
    root.append(&actions);
    window.set_default_widget(Some(&convert_btn));

    // --- progress / status / log ---
    let pbar = ProgressBar::new();
    root.append(&pbar);

    let status = Label::new(Some("Choose a video to begin."));
    status.set_wrap(true);
    status.set_xalign(0.0);
    root.append(&status);

    let log_view = TextView::new();
    log_view.set_editable(false);
    log_view.set_cursor_visible(false);
    log_view.set_monospace(true);
    let log_scroll = ScrolledWindow::new();
    log_scroll.set_child(Some(&log_view));
    log_scroll.set_hexpand(true);
    log_scroll.set_vexpand(true);
    root.append(&log_scroll);

    let widgets = Widgets {
        src_label,
        out_label,
        res_drop: res_drop.clone(),
        preset_drop: preset_drop.clone(),
        crf_drop: crf_drop.clone(),
        audio_drop: audio_drop.clone(),
        back_drop: back_drop.clone(),
        sigma_spin: sigma_spin.clone(),
        preview,
        status,
        pbar,
        log_view,
        convert_btn: convert_btn.clone(),
        subs_btn: subs_btn.clone(),
        cancel_btn: cancel_btn.clone(),
        retry_btn: retry_btn.clone(),
    };

    let state: AppState = Rc::new(RefCell::new(State {
        src_path: None,
        out_path: None,
        out_dir,
        busy: false,
        is_whisper: false,
        indeterminate: false,
        duration: 0.0,
        settings: Settings::default(),
        pending_srt: None,
        child: None,
        pulse_source: None,
        widgets,
    }));

    // Sync app settings from widgets, then refresh dependent UI.
    on_setting_changed(&state);
    sync_backdrop_widgets(&state);

    // --- callbacks ---
    {
        let s = state.clone();
        let w = window.clone();
        pick_btn.connect_clicked(move |_| on_choose_input(&s, &w));
    }
    {
        let s = state.clone();
        let w = window.clone();
        retry_btn.connect_clicked(move |_| on_choose_input(&s, &w));
    }
    {
        let s = state.clone();
        browse_btn.connect_clicked(move |_| on_browse_files(&s));
    }
    {
        let s = state.clone();
        let w = window.clone();
        dir_btn.connect_clicked(move |_| on_choose_dir(&s, &w));
    }
    {
        let s = state.clone();
        open_dir_btn.connect_clicked(move |_| {
            let dir = s.borrow().out_dir.clone();
            open_dir(&dir);
        });
    }
    connect_drop_down(&res_drop, &state);
    connect_drop_down(&preset_drop, &state);
    connect_drop_down(&crf_drop, &state);
    connect_drop_down(&audio_drop, &state);
    connect_drop_down(&back_drop, &state);
    {
        let s = state.clone();
        sigma_spin.connect_value_changed(move |_| on_setting_changed(&s));
    }
    {
        let s = state.clone();
        convert_btn.connect_clicked(move |_| on_convert(&s));
    }
    {
        let s = state.clone();
        subs_btn.connect_clicked(move |_| on_subtitles(&s));
    }
    {
        let s = state.clone();
        cancel_btn.connect_clicked(move |_| on_cancel(&s));
    }

    window.present();
}

fn main() {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run();
}
