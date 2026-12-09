//! FFmpeg batch worker for local videos.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rust_i18n::t;
use serde::Deserialize;

// Exclude network protocols and demuxers such as HLS and concat that could open other files.
const CONTAINERS: &str = concat!(
    "mov,matroska,webm,avi,asf,flv,mpeg,mpegvideo,mpegts,",
    "mxf,gxf,wtv,rm,ogg,nut,ivf,m4v,h264,hevc,h263,vc1,av1,obu"
);
const PROBE_LIMIT: u64 = 1024 * 1024;
const DIAGNOSTIC_LIMIT: u64 = 12 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Preset {
    #[default]
    Mp4,
    Webm,
    MkvCopy,
    Mp4Copy,
}

impl Preset {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Mp4 | Self::Mp4Copy => "mp4",
            Self::MkvCopy => "mkv",
            Self::Webm => "webm",
        }
    }

    pub(crate) const fn transcodes(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Resolution {
    #[default]
    Original,
    Limit(u32),
}

impl Resolution {
    pub(crate) fn limits(sources: impl Iterator<Item = u32>) -> impl Iterator<Item = u32> {
        let max = sources.max().unwrap_or_default();
        [4320, 2160, 1440, 1080, 720, 540, 480, 360, 240, 144]
            .into_iter()
            .filter(move |edge| *edge <= max)
    }

    fn filter(self) -> String {
        match self {
            Self::Original => "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_owned(),
            Self::Limit(edge) => format!(
                "scale=w='if(gte(iw,ih),iw,min(iw,{edge}))':h='if(gte(iw,ih),min(ih,{edge}),ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
            ),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Quality {
    High,
    #[default]
    Balanced,
    Small,
    Crf(u8),
    Bitrate(u8),
    Lossless,
}

impl Quality {
    pub(crate) fn advanced(preset: Preset) -> impl Iterator<Item = Self> {
        let crf = if preset == Preset::Webm {
            [20, 26, 32, 38, 44]
        } else {
            [14, 18, 23, 28, 32]
        };
        crf.into_iter()
            .map(Self::Crf)
            .chain([2, 5, 10, 20].into_iter().map(Self::Bitrate))
            .chain((preset == Preset::Webm).then_some(Self::Lossless))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) preset: Preset,
    pub(crate) resolution: Resolution,
    pub(crate) quality: Quality,
    pub(crate) discard_extra_tracks: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct BatchInput {
    pub(crate) source: PathBuf,
    pub(crate) name: Option<String>,
    pub(crate) destination: Option<PathBuf>,
    pub(crate) options: Options,
}

pub(crate) fn validate_output_name(
    name: &str,
    preset: Preset,
) -> Result<(), iris_core::path::NameError> {
    iris_core::path::validate_file_name(name)?;
    iris_core::path::validate_file_name(&format!("{name}.{}", preset.extension()))
}

pub(crate) enum Event {
    Started(usize),
    Probed(usize, MediaInfo),
    Progress(f32),
    Completed(usize, Result<PathBuf, String>),
    Failed(String),
    Finished { cancelled: bool },
}

pub(crate) struct MediaInfo {
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) codec: Option<String>,
    pub(crate) audio: usize,
    pub(crate) subtitles: usize,
}

impl MediaInfo {
    pub(crate) fn short_edge(&self) -> Option<u32> {
        Some(self.width?.min(self.height?))
    }
}

pub(crate) fn is_video(path: &Path) -> bool {
    path.is_absolute()
        && !iris_core::remote::is_remote(path)
        && path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                let extension = ext.to_ascii_lowercase();
                iris_core::filetype::kind_for_extension(&extension)
                    == iris_core::filetype::FileKind::Video
                    || matches!(
                        extension.as_str(),
                        "mts"
                            | "m2ts"
                            | "m2t"
                            | "ts"
                            | "trp"
                            | "tp"
                            | "tod"
                            | "mod"
                            | "vob"
                            | "evo"
                            | "mpe"
                            | "m1v"
                            | "m2v"
                            | "mxf"
                            | "gxf"
                            | "wtv"
                            | "dvr-ms"
                            | "rm"
                            | "rmvb"
                            | "ogv"
                            | "ogm"
                            | "nut"
                            | "ivf"
                            | "3gp"
                            | "3gpp"
                            | "3g2"
                            | "f4v"
                            | "h264"
                            | "264"
                            | "h265"
                            | "265"
                            | "hevc"
                            | "h263"
                            | "vc1"
                            | "obu"
                    )
            })
}

pub(crate) fn run(inputs: Vec<BatchInput>, cancel: &AtomicBool, events: &flume::Sender<Event>) {
    let _activity = crate::uninstall::busy::Work::Files.hold();
    let runtime = crate::extensions::video_tools::prepare(cancel);
    let ffmpeg = runtime
        .as_ref()
        .map(|runtime| runtime.path.clone())
        .map_err(|error| {
            t!("video_convert.prepare_failed", error = error.to_string()).into_owned()
        });
    run_batch(&inputs, ffmpeg, cancel, events);
}

pub(crate) fn inspect(
    inputs: Vec<(usize, PathBuf)>,
    cancel: &AtomicBool,
    results: &flume::Sender<(usize, MediaInfo)>,
) {
    if !inputs.iter().any(|(_, path)| path.is_file()) {
        return;
    }
    let _activity = crate::uninstall::busy::Work::Files.hold();
    let Ok(ffmpeg) = crate::extensions::video_tools::prepare(cancel) else {
        return;
    };
    let Ok(tools) = Tools::open(&ffmpeg.path, Preset::MkvCopy, cancel) else {
        return;
    };
    for (index, input) in inputs {
        if cancelled(cancel) {
            break;
        }
        if let Ok(probe) = tools.probe(&input, cancel)
            && let Some(video) = probe.video()
            && results.send((index, probe.media(video))).is_err()
        {
            break;
        }
    }
}

fn run_batch(
    inputs: &[BatchInput],
    ffmpeg: Result<PathBuf, String>,
    cancel: &AtomicBool,
    events: &flume::Sender<Event>,
) {
    match ffmpeg {
        Ok(ffmpeg) => {
            let mut encoders = HashMap::new();
            for (index, input) in inputs.iter().enumerate() {
                if cancelled(cancel) || events.send(Event::Started(index)).is_err() {
                    break;
                }
                let destination = input
                    .destination
                    .as_deref()
                    .or_else(|| input.source.parent());
                let result = (|| {
                    let tools = encoders
                        .entry(input.options.preset)
                        .or_insert_with(|| Tools::open(&ffmpeg, input.options.preset, cancel))
                        .as_ref()
                        .map_err(Clone::clone)?;
                    let destination = destination
                        .ok_or_else(|| t!("video_convert.invalid_input").into_owned())?;
                    tools.convert(input, destination, cancel, |event| {
                        let _ = events.send(match event {
                            ConversionProgress::Probed(info) => Event::Probed(index, info),
                            ConversionProgress::Fraction(value) => Event::Progress(value),
                        });
                    })
                })();
                if cancelled(cancel) && result.is_err() {
                    break;
                }
                if events.send(Event::Completed(index, result)).is_err() {
                    break;
                }
            }
        }
        Err(error) if !cancelled(cancel) => {
            let _ = events.send(Event::Failed(error));
        }
        Err(_) => {}
    }
    let _ = events.send(Event::Finished {
        cancelled: cancelled(cancel),
    });
}

enum ConversionProgress {
    Probed(MediaInfo),
    Fraction(f32),
}

fn cancelled(flag: &AtomicBool) -> bool {
    flag.load(Ordering::Relaxed)
}

#[derive(Clone, Copy)]
enum Encoder {
    X264,
    MediaFoundation,
    Vp9,
}

impl Encoder {
    fn configure(self, command: &mut Command, quality: Quality) -> Result<(), String> {
        let basic = match quality {
            Quality::High => Some(0),
            Quality::Balanced => Some(1),
            Quality::Small => Some(2),
            _ => None,
        };
        let levels = match self {
            Self::X264 => {
                command.args(["-c:v", "libx264", "-preset", "medium"]);
                [18, 23, 28]
            }
            Self::Vp9 => {
                command.args(["-c:v", "libvpx-vp9", "-cpu-used", "4"]);
                [24, 32, 40]
            }
            Self::MediaFoundation => {
                let index =
                    basic.ok_or_else(|| t!("video_convert.advanced_unsupported").into_owned())?;
                command.args([
                    "-c:v",
                    "h264_mf",
                    "-rate_control",
                    "quality",
                    "-quality",
                    ["90", "75", "55"][index],
                ]);
                return Ok(());
            }
        };
        match quality {
            Quality::Bitrate(mbps) => {
                command.args(["-b:v", &format!("{mbps}M")]);
            }
            Quality::Lossless if matches!(self, Self::Vp9) => {
                command.args(["-lossless", "1", "-b:v", "0"]);
            }
            Quality::Lossless => return Err(t!("video_convert.advanced_unsupported").into_owned()),
            _ => {
                let crf = match quality {
                    Quality::Crf(crf) => crf,
                    _ => levels[basic.unwrap_or(1)],
                };
                if matches!(self, Self::Vp9) {
                    command.args(["-b:v", "0"]);
                }
                command.args(["-crf", &crf.to_string()]);
            }
        }
        Ok(())
    }
}

struct Tools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    encoder: Option<Encoder>,
}

impl Tools {
    fn open(ffmpeg: &Path, preset: Preset, cancel: &AtomicBool) -> Result<Self, String> {
        if !ffmpeg.is_absolute()
            || iris_core::remote::is_remote(ffmpeg)
            || !ffmpeg
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("ffmpeg.exe"))
        {
            return Err(t!("video_convert.tools_incomplete").into_owned());
        }
        let ffprobe = ffmpeg.with_file_name("ffprobe.exe");
        if !ffmpeg.is_file() || !ffprobe.is_file() {
            return Err(t!("video_convert.tools_incomplete").into_owned());
        }
        let encoder = if preset.transcodes() {
            let mut command = tool(ffmpeg);
            command.args(["-hide_banner", "-encoders"]);
            let list = read_output(command, cancel)?;
            let has = |encoder| {
                list.lines()
                    .any(|line| line.split_whitespace().nth(1) == Some(encoder))
            };
            Some(if preset == Preset::Webm {
                if !has("libvpx-vp9") || !has("libopus") {
                    return Err(t!("video_convert.missing_webm_encoder").into_owned());
                }
                Encoder::Vp9
            } else if has("libx264") {
                Encoder::X264
            } else if has("h264_mf") {
                Encoder::MediaFoundation
            } else {
                return Err(t!("video_convert.missing_encoder").into_owned());
            })
        } else {
            None
        };
        Ok(Self {
            ffmpeg: ffmpeg.to_owned(),
            ffprobe,
            encoder,
        })
    }

    fn probe(&self, path: &Path, cancel: &AtomicBool) -> Result<Probe, String> {
        let mut command = tool(&self.ffprobe);
        command.args([
            "-v", "error", "-protocol_whitelist", "file", "-format_whitelist", CONTAINERS,
            "-show_entries", "format=duration:stream=index,codec_type,codec_name,width,height,duration,color_transfer,field_order:stream_disposition=attached_pic",
            "-of", "json", "-i",
        ]);
        command.arg(path);
        let json = read_output(command, cancel)?;
        serde_json::from_str(&json).map_err(|error| error.to_string())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps subprocess staging and publication together"
    )]
    fn convert(
        &self,
        input: &BatchInput,
        destination: &Path,
        cancel: &AtomicBool,
        update: impl Fn(ConversionProgress) + Send,
    ) -> Result<PathBuf, String> {
        let options = &input.options;
        let source = &input.source;
        if !is_video(source)
            || !source.is_file()
            || !destination.is_absolute()
            || iris_core::remote::is_remote(destination)
            || !destination.is_dir()
        {
            return Err(t!("video_convert.invalid_input").into_owned());
        }
        let extension = options.preset.extension();
        let stem = if let Some(name) = &input.name {
            validate_output_name(name, options.preset).map_err(|error| error.to_string())?;
            name.as_ref()
        } else {
            source
                .file_stem()
                .ok_or_else(|| t!("video_convert.invalid_input").into_owned())?
        };
        let probe = self.probe(source, cancel)?;
        let video = probe
            .video()
            .ok_or_else(|| t!("video_convert.no_video").into_owned())?;
        update(ConversionProgress::Probed(probe.media(video)));
        let staged = tempfile::Builder::new()
            .prefix(".iris-video-")
            .suffix(&format!(".{extension}"))
            .tempfile_in(destination)
            .map_err(|error| error.to_string())?
            .into_temp_path();
        let mut command = tool(&self.ffmpeg);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-nostats",
            "-progress",
            "pipe:1",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            CONTAINERS,
            "-i",
        ]);
        command.arg(source);
        if let Some(encoder) = self.encoder {
            if matches!(
                video.color_transfer.as_deref(),
                Some("smpte2084" | "arib-std-b67")
            ) {
                return Err(t!("video_convert.hdr_copy").into_owned());
            }
            if !options.discard_extra_tracks
                && probe.streams.iter().any(|stream| {
                    stream.index != video.index && stream.codec_type.as_deref() != Some("audio")
                })
            {
                return Err(t!("video_convert.extra_tracks").into_owned());
            }
            command.args(["-map", &format!("0:{}", video.index), "-map", "0:a?"]);
            let filter = if matches!(
                video.field_order.as_deref(),
                Some("tt" | "bb" | "tb" | "bt")
            ) {
                format!(
                    "bwdif=mode=send_frame:deint=all,{}",
                    options.resolution.filter()
                )
            } else {
                options.resolution.filter()
            };
            command.args(["-vf", &filter, "-pix_fmt", "yuv420p"]);
            encoder.configure(&mut command, options.quality)?;
            if matches!(encoder, Encoder::Vp9) {
                command.args(["-c:a", "libopus", "-b:a", "128k"]);
            } else {
                command.args(["-c:a", "aac", "-b:a", "192k"]);
            }
        } else {
            command.args(["-map", "0", "-c", "copy"]);
        }
        if extension == "mp4" {
            command.args(["-movflags", "+faststart"]);
        }
        // Overwriting is only allowed on the unique file reserved for this attempt.
        command.arg("-y").arg(staged.as_os_str());
        let duration = probe.duration();
        let result = run_tool(command, cancel, move |stdout| {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(progress) = progress(&line, duration) {
                    update(ConversionProgress::Fraction(progress));
                }
            }
        });
        result?;
        let result = self.probe(&staged, cancel)?;
        if cancelled(cancel) {
            return Err(t!("video_convert.cancelled").into_owned());
        }
        let codec = result.video().and_then(|video| video.codec_name.as_deref());
        let expected = match options.preset {
            Preset::Mp4 => codec == Some("h264"),
            Preset::Webm => codec == Some("vp9"),
            Preset::Mp4Copy | Preset::MkvCopy => result.video().is_some(),
        };
        if !expected {
            return Err(t!("video_convert.invalid_output").into_owned());
        }
        publish(staged, destination, stem, extension, cancel)
    }
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
}

#[derive(Deserialize)]
struct Stream {
    index: usize,
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    color_transfer: Option<String>,
    field_order: Option<String>,
    duration: Option<String>,
    disposition: Option<Disposition>,
}

#[derive(Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

impl Probe {
    fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|stream| {
            stream.codec_type.as_deref() == Some("video")
                && stream
                    .disposition
                    .as_ref()
                    .is_none_or(|flags| flags.attached_pic == 0)
        })
    }

    fn media(&self, video: &Stream) -> MediaInfo {
        let count = |kind| {
            self.streams
                .iter()
                .filter(|stream| stream.codec_type.as_deref() == Some(kind))
                .count()
        };
        MediaInfo {
            width: video.width,
            height: video.height,
            codec: video.codec_name.clone(),
            audio: count("audio"),
            subtitles: count("subtitle"),
        }
    }

    fn duration(&self) -> Option<f64> {
        let seconds = |value: &str| {
            value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.)
        };
        self.format
            .as_ref()
            .and_then(|format| format.duration.as_deref())
            .and_then(seconds)
            .or_else(|| self.video()?.duration.as_deref().and_then(seconds))
    }
}

fn progress(line: &str, duration: Option<f64>) -> Option<f32> {
    let micros = line.strip_prefix("out_time_us=")?.parse::<i64>().ok()?;
    Some((micros as f64 / 1_000_000. / duration?).clamp(0., 0.99) as f32)
}

fn publish(
    mut staged: tempfile::TempPath,
    directory: &Path,
    stem: &std::ffi::OsStr,
    extension: &str,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    for index in 1..=9999 {
        if cancelled(cancel) {
            return Err(t!("video_convert.cancelled").into_owned());
        }
        let mut name = OsString::from(stem);
        if index > 1 {
            name.push(format!(" ({index})"));
        }
        name.push(format!(".{extension}"));
        let path = directory.join(name);
        match staged.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => staged = err.path,
            Err(err) => return Err(err.error.to_string()),
        }
    }
    Err(t!("video_convert.names_taken").into_owned())
}

fn tool(path: &Path) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    iris_platform::windows::process::as_background_helper(&mut command);
    if let Some(folder) = path.parent() {
        command.current_dir(folder);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn read_output(command: Command, cancel: &AtomicBool) -> Result<String, String> {
    run_tool(command, cancel, |stdout| {
        let (output, truncated) = drain(stdout, PROBE_LIMIT);
        if truncated {
            Err(t!("video_convert.invalid_output").into_owned())
        } else {
            String::from_utf8(output).map_err(|error| error.to_string())
        }
    })?
}

fn drain(mut pipe: impl Read, limit: u64) -> (Vec<u8>, bool) {
    let mut output = Vec::new();
    let _ = (&mut pipe).take(limit + 1).read_to_end(&mut output);
    let truncated = output.len() as u64 > limit;
    output.truncate(limit as usize);
    let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    (output, truncated)
}

fn run_tool<T: Send>(
    mut command: Command,
    cancel: &AtomicBool,
    output: impl FnOnce(std::process::ChildStdout) -> T + Send,
) -> Result<T, String> {
    if cancelled(cancel) {
        return Err(t!("video_convert.cancelled").into_owned());
    }
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    #[cfg(windows)]
    iris_platform::windows::process::end_with_arke(&child);
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(t!("video_convert.invalid_output").into_owned());
    };
    std::thread::scope(|scope| {
        let out = scope.spawn(move || output(stdout));
        let err = scope.spawn(move || drain(stderr, DIAGNOSTIC_LIMIT).0);
        let status = loop {
            if cancelled(cancel) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(t!("video_convert.cancelled").into_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error.to_string());
                }
            }
        };
        if !status.success() {
            let diagnostic = err.join().unwrap_or_default();
            let diagnostic = String::from_utf8_lossy(&diagnostic);
            let detail = diagnostic.trim();
            return Err(if detail.is_empty() {
                status.to_string()
            } else {
                detail.to_owned()
            });
        }
        out.join()
            .ok()
            .ok_or_else(|| t!("video_convert.invalid_output").into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_conversion_preserves_existing_files_and_cancel_discards_output() {
        let folder = tempfile::tempdir().unwrap();
        let original = folder.path().join("视频.mp4");
        std::fs::write(&original, b"original").unwrap();
        let stage = tempfile::NamedTempFile::new_in(folder.path())
            .unwrap()
            .into_temp_path();
        std::fs::write(&stage, b"converted").unwrap();
        let cancel = AtomicBool::new(false);
        let result = publish(
            stage,
            folder.path(),
            original.file_stem().unwrap(),
            "mp4",
            &cancel,
        )
        .unwrap();
        assert_eq!(result.file_name().unwrap(), "视频 (2).mp4");
        assert_eq!(std::fs::read(original).unwrap(), b"original");
        assert_eq!(std::fs::read(result).unwrap(), b"converted");

        let stage = tempfile::NamedTempFile::new_in(folder.path())
            .unwrap()
            .into_temp_path();
        let staged_path = stage.to_path_buf();
        cancel.store(true, Ordering::Relaxed);
        assert!(publish(stage, folder.path(), "abort".as_ref(), "mp4", &cancel).is_err());
        assert!(!staged_path.exists());
        assert!(!folder.path().join("abort.mp4").exists());
    }

    #[test]
    fn progress_uses_microseconds_and_waits_for_publication_before_finishing() {
        assert_eq!(progress("out_time_us=500000", Some(2.)), Some(0.25));
        assert_eq!(progress("out_time_us=5000000", Some(2.)), Some(0.99));
        assert_eq!(progress("out_time_us=N/A", Some(2.)), None);
        assert_eq!(progress("out_time_us=5", None), None);
    }

    #[test]
    fn camera_and_broadcast_files_are_conversion_inputs() {
        let folder = std::env::current_dir().unwrap();
        for name in [
            "camera.MTS",
            "camera.m2ts",
            "broadcast.ts",
            "disc.VOB",
            "archive.MXF",
            "tape.rmvb",
        ] {
            assert!(is_video(&folder.join(name)), "{name}");
        }
        for name in ["camera.mts.txt", "playlist.m3u8", "video.url"] {
            assert!(!is_video(&folder.join(name)), "{name}");
        }
    }

    #[test]
    fn output_names_and_resolution_choices_match_the_batch() {
        assert!(validate_output_name("家庭录像.剪辑", Preset::Webm).is_ok());
        for name in ["..", "..\\outside", "CON", "name:other", "ending."] {
            assert!(validate_output_name(name, Preset::Mp4).is_err(), "{name}");
        }
        assert!(validate_output_name(&"a".repeat(252), Preset::Mp4).is_err());
        assert_eq!(
            Resolution::limits([240, 1080].into_iter()).collect::<Vec<_>>(),
            [1080, 720, 540, 480, 360, 240, 144]
        );
        assert_eq!(Resolution::limits([96].into_iter()).count(), 0);
    }

    #[test]
    #[ignore = "requires IRIS_FFMPEG_TEST pointing at a Windows FFmpeg build with libx264"]
    #[expect(
        clippy::too_many_lines,
        reason = "checks formats, presets and output profiles with one runtime"
    )]
    fn video_conversion_works_with_ffmpeg() {
        let ffmpeg = PathBuf::from(std::env::var_os("IRIS_FFMPEG_TEST").unwrap());
        let folder = tempfile::tempdir().unwrap();
        let input = folder.path().join("Iris 视频.mov");
        let other = folder.path().join("Iris 片段.MTS");
        let cancel = AtomicBool::new(false);
        let mut make = tool(&ffmpeg);
        make.args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440",
            "-t",
            "0.6",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
        ])
        .arg(&input);
        read_output(make, &cancel).unwrap();
        let mut make_mts = tool(&ffmpeg);
        make_mts
            .args(["-v", "error", "-i"])
            .arg(&input)
            .args([
                "-vf",
                "transpose=clock,tinterlace=mode=interleave_top",
                "-c:v",
                "libx264",
                "-flags",
                "+ilme+ildct",
                "-x264-params",
                "tff=1",
                "-c:a",
                "ac3",
                "-mpegts_m2ts_mode",
                "1",
                "-f",
                "mpegts",
            ])
            .arg(&other);
        read_output(make_mts, &cancel).unwrap();
        let original = std::fs::read(&input).unwrap();
        let original_mts = std::fs::read(&other).unwrap();
        let tools = Tools::open(&ffmpeg, Preset::MkvCopy, &cancel).unwrap();
        let media = tools.probe(&other, &cancel).unwrap();
        assert!(matches!(
            media.video().unwrap().field_order.as_deref(),
            Some("tt" | "tb")
        ));

        for (preset, quality) in [
            (Preset::Mp4, Quality::Crf(18)),
            (Preset::Webm, Quality::Bitrate(2)),
            (Preset::Webm, Quality::Lossless),
            (Preset::MkvCopy, Quality::Balanced),
            (Preset::Mp4Copy, Quality::Balanced),
        ] {
            let options = Options {
                preset,
                resolution: Resolution::Limit(if quality == Quality::Lossless {
                    360
                } else {
                    144
                }),
                quality,
                ..Options::default()
            };
            let inputs = vec![
                BatchInput {
                    source: input.clone(),
                    name: Some("我的输出".into()),
                    options,
                    ..BatchInput::default()
                },
                BatchInput {
                    source: other.clone(),
                    name: None,
                    options,
                    ..BatchInput::default()
                },
            ];
            let (events, result) = flume::unbounded();
            run_batch(&inputs, Ok(ffmpeg.clone()), &cancel, &events);
            let events: Vec<_> = result.try_iter().collect();
            assert!(matches!(
                events.last(),
                Some(Event::Finished { cancelled: false })
            ));
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, Event::Progress(_)))
            );
            let tools = Tools::open(&ffmpeg, preset, &cancel).unwrap();
            if let Some(event) = events
                .iter()
                .find(|event| matches!(event, Event::Failed(_) | Event::Completed(_, Err(_))))
            {
                match event {
                    Event::Failed(error) | Event::Completed(_, Err(error)) => {
                        panic!("{}: {error}", preset.extension())
                    }
                    _ => unreachable!(),
                }
            }
            let outputs: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    Event::Completed(_, Ok(path)) => Some(path),
                    _ => None,
                })
                .collect();
            assert_eq!(outputs.len(), 2);
            for (path, source) in outputs.into_iter().zip([&input, &other]) {
                assert_eq!(path.extension().unwrap(), preset.extension());
                let expected_name = if source == &input {
                    "我的输出"
                } else {
                    "Iris 片段"
                };
                assert!(
                    path.file_stem()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(expected_name)
                );
                let video = tools.probe(path, &cancel).unwrap();
                let (video_codec, audio_codec) = if preset == Preset::Webm {
                    ("vp9", "opus")
                } else if preset.transcodes() || source == &input {
                    ("h264", "aac")
                } else {
                    ("h264", "ac3")
                };
                let primary = video.video().unwrap();
                assert_eq!(primary.codec_name.as_deref(), Some(video_codec));
                if preset.transcodes() {
                    let expected = match (quality == Quality::Lossless, source == &input) {
                        (false, true) => (192, 144),
                        (false, false) => (144, 192),
                        (true, true) => (320, 240),
                        (true, false) => (240, 320),
                    };
                    assert_eq!(primary.width.zip(primary.height), Some(expected));
                    assert!(!matches!(
                        primary.field_order.as_deref(),
                        Some("tt" | "bb" | "tb" | "bt")
                    ));
                }
                assert!(
                    video
                        .streams
                        .iter()
                        .any(|s| s.codec_name.as_deref() == Some(audio_codec))
                );
            }
        }
        let exports = folder.path().join("exports");
        std::fs::create_dir(&exports).unwrap();
        let (send, received) = flume::unbounded();
        run_batch(
            &[
                BatchInput {
                    source: input.clone(),
                    name: Some("复用".into()),
                    destination: Some(exports.clone()),
                    options: Options {
                        preset: Preset::MkvCopy,
                        ..Options::default()
                    },
                },
                BatchInput {
                    source: other.clone(),
                    name: Some("竖屏".into()),
                    options: Options {
                        preset: Preset::Webm,
                        resolution: Resolution::Limit(144),
                        ..Options::default()
                    },
                    ..BatchInput::default()
                },
            ],
            Ok(ffmpeg.clone()),
            &cancel,
            &send,
        );
        let paths: Vec<_> = received
            .try_iter()
            .filter_map(|event| match event {
                Event::Completed(_, result) => Some(result.unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(
            paths,
            [exports.join("复用.mkv"), folder.path().join("竖屏.webm")]
        );
        assert_eq!(std::fs::read(input).unwrap(), original);
        assert_eq!(std::fs::read(other).unwrap(), original_mts);

        let large = folder.path().join("large.avi");
        let mut make_large = tool(&ffmpeg);
        make_large
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1920x1080:rate=25",
                "-t",
                "1",
                "-c:v",
                "rawvideo",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&large);
        read_output(make_large, &cancel).unwrap();
        assert!(large.metadata().unwrap().len() > 64 * 1024 * 1024);
        let tools = Tools::open(&ffmpeg, Preset::Mp4, &cancel).unwrap();
        let reduced = tools
            .convert(
                &BatchInput {
                    source: large,
                    options: Options {
                        resolution: Resolution::Limit(720),
                        ..Options::default()
                    },
                    ..BatchInput::default()
                },
                folder.path(),
                &cancel,
                |_| {},
            )
            .unwrap();
        let probe = tools.probe(&reduced, &cancel).unwrap();
        let video = probe.video().unwrap();
        assert_eq!((video.width, video.height), (Some(1280), Some(720)));

        std::thread::scope(|scope| {
            let mut running = tool(&ffmpeg);
            running.args([
                "-v", "error", "-re", "-f", "lavfi", "-i", "testsrc2", "-t", "4", "-f", "null", "-",
            ]);
            let time = std::time::Instant::now();
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                cancel.store(true, Ordering::Relaxed);
            });
            assert_eq!(
                read_output(running, &cancel).unwrap_err(),
                t!("video_convert.cancelled")
            );
            assert!(time.elapsed() < Duration::from_secs(3));
        });
    }
}
