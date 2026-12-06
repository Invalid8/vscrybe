use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use crate::engine::transcribe::{DEFAULT_LANGUAGE, Engine, LANGUAGES, is_language};
use crate::engine::transcript::{Transcript, clock};
use crate::engine::{models, probe_duration};
use crate::web::AUDIO_EXTENSIONS;

const READY: &str = "VSCRYBE_READY";

#[derive(Parser)]
#[command(about = "Convert audio and voice notes to text, locally.", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Transcribe files or folders, writing a .txt next to each
    Transcribe {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Output format
        #[arg(long, value_enum, default_value_t = Format::Txt)]
        format: Format,
        /// Write the transcripts into this folder instead of next to each file
        #[arg(long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
        /// small (Fast), large-v3-turbo (Accurate), or a model you added (see `vscrybe models`)
        #[arg(short, long, default_value = models::DEFAULT)]
        model: String,
        /// Language spoken in the recordings, as a code such as en, fr or yo
        #[arg(short, long, default_value = DEFAULT_LANGUAGE)]
        language: String,
        /// Words to expect, such as names and terms: "pelvimetry, haemoglobin, Dr Adeyemi"
        #[arg(short, long)]
        prompt: Option<String>,
        /// Prefix each line with [m:ss] (txt only)
        #[arg(short, long)]
        timestamps: bool,
        /// Redo files that already have a transcript
        #[arg(short, long)]
        force: bool,
        /// Print transcripts instead of writing files
        #[arg(long)]
        stdout: bool,
    },
    /// List, add or remove Whisper models
    Models {
        #[command(subcommand)]
        action: Option<ModelAction>,
    },
    /// Run the web UI on 127.0.0.1 and print its URL when ready
    Serve {
        /// Port to listen on (default: any free port)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Stop when the parent process closes stdin
        #[arg(long)]
        exit_with_stdin: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Txt,
    Srt,
    Vtt,
    Json,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Txt => "txt",
            Format::Srt => "srt",
            Format::Vtt => "vtt",
            Format::Json => "json",
        }
    }

    fn render(self, transcript: &Transcript, timestamps: bool) -> String {
        match self {
            Format::Txt if timestamps => transcript.timestamped(),
            Format::Txt => transcript.text(),
            Format::Srt => transcript.srt(),
            Format::Vtt => transcript.vtt(),
            Format::Json => transcript.json(),
        }
    }
}

struct Output {
    format: Format,
    timestamps: bool,
    out_dir: Option<PathBuf>,
    stdout: bool,
}

impl Output {
    fn path(&self, audio: &Audio) -> PathBuf {
        let base = match &self.out_dir {
            Some(dir) => dir.join(&audio.relative),
            None => audio.path.clone(),
        };
        base.with_extension(self.format.extension())
    }
}

#[derive(Subcommand)]
enum ModelAction {
    /// List every model and whether it is ready to use
    List,
    /// Add a CTranslate2 Whisper model from Hugging Face (owner/name) or a folder
    Add {
        /// A Hugging Face model id such as Sunbird/faster-whisper-51-african-languages, or a folder
        source: String,
        /// The name to show for it
        #[arg(long)]
        name: String,
    },
    /// Remove a model you added, deleting its downloaded files
    Remove { model: String },
}

fn manage_models(action: Option<ModelAction>) -> ExitCode {
    let result = match action.unwrap_or(ModelAction::List) {
        ModelAction::List => {
            for model in models::all() {
                let kind = if model.builtin { "built in" } else { "added" };
                let ready = if model.is_ready() { "ready" } else { "not downloaded" };
                println!("{:<28} {:<24} {kind}, {ready}", model.name, model.label);
            }
            Ok(())
        }
        ModelAction::Add { source, name } => {
            let folder = PathBuf::from(&source);
            let adding = if folder.is_dir() { models::Adding::Folder(folder) } else { models::Adding::Repo(source) };
            models::add(adding, &name).map(|model| {
                println!("Added {} as {}. Use it with: {} transcribe -m {} …", model.label, model.name, crate::ID, model.name)
            })
        }
        ModelAction::Remove { model } => models::remove(&model).map(|()| println!("Removed {model}.")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

struct Audio {
    path: PathBuf,
    relative: PathBuf,
}

fn collect_audio(paths: &[PathBuf]) -> Vec<Audio> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<Audio>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_lowercase().as_str())) {
                let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                out.push(Audio { path, relative });
            }
        }
    }
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(path, path, &mut files);
        } else if path.is_file() {
            files.push(Audio { path: path.clone(), relative: path.file_name().unwrap_or_default().into() });
        }
    }
    files
}

struct Progress {
    file: PathBuf,
    audio: Option<f64>,
    started: Instant,
    live: bool,
    width: usize,
    reported: (Instant, f64),
}

impl Progress {
    fn start(path: &Path) -> Self {
        eprintln!("...   {}", path.display());
        let started = Instant::now();
        Self {
            file: path.to_path_buf(),
            audio: probe_duration(path),
            started,
            live: std::io::stderr().is_terminal(),
            width: 0,
            reported: (started, 0.0),
        }
    }

    fn update(&mut self, fraction: f64) {
        let percent = format!("{:>3}%", (fraction * 100.0).floor());
        let position = self.audio.map(|total| format!("  {} / {}", clock(total * fraction), clock(total))).unwrap_or_default();
        if self.live {
            let left = remaining(self.started.elapsed(), fraction).map(|left| format!("  about {} left", clock(left))).unwrap_or_default();
            self.redraw(&format!("      {percent}{position}{left}"));
            return;
        }
        let (at, last) = self.reported;
        if fraction >= last + QUIET_STEP || (fraction > last && at.elapsed() >= QUIET_INTERVAL) {
            eprintln!("      {percent}{position}  {}", self.file.display());
            self.reported = (Instant::now(), fraction);
        }
    }

    fn redraw(&mut self, line: &str) {
        let width = line.chars().count();
        let mut stderr = std::io::stderr().lock();
        let _ = write!(stderr, "\r{line}{:pad$}", "", pad = self.width.saturating_sub(width));
        let _ = stderr.flush();
        self.width = width;
    }

    fn clear(&mut self) {
        if self.width > 0 {
            self.redraw("");
            eprint!("\r");
        }
    }

    fn done(&self, written: &Path, audio: f64, model: &str) {
        let elapsed = self.started.elapsed().as_secs_f64();
        let summary = format!("{} of audio in {} ({:.1}× real time)", clock(audio), clock(elapsed), audio / elapsed.max(0.001));
        eprintln!("done  {}  {summary}", written.display());
        let name = self.file.file_name().unwrap_or_default().to_string_lossy();
        log::info!("Transcribed {name} with {model}: {summary}");
    }
}

const QUIET_STEP: f64 = 0.1;
const QUIET_INTERVAL: Duration = Duration::from_secs(30);

fn remaining(elapsed: Duration, fraction: f64) -> Option<f64> {
    (fraction > 0.0).then(|| elapsed.as_secs_f64() * (1.0 - fraction) / fraction)
}

fn transcribe(paths: &[PathBuf], model: &str, language: &str, prompt: &str, output: &Output, force: bool) -> ExitCode {
    crate::setup_logging();
    if models::find(model).is_none() {
        eprintln!("Unknown model “{model}”. Use one of: {}.", models::all().iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "));
        return ExitCode::FAILURE;
    }
    if !is_language(language) {
        eprintln!("Unknown language “{language}”. Use one of: {}.", LANGUAGES.iter().map(|l| l.0).collect::<Vec<_>>().join(", "));
        return ExitCode::FAILURE;
    }
    let files = collect_audio(paths);
    if files.is_empty() {
        eprintln!("No audio files found.");
        return ExitCode::FAILURE;
    }
    if !models::is_ready(model) {
        eprintln!("Downloading the {} model (one time only)...", models::label(model));
    }
    let engine = match Engine::load(model) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let headers = output.stdout && files.len() > 1 && !matches!(output.format, Format::Json);
    let mut printed = false;
    let mut failed = 0;
    for audio in &files {
        let path = &audio.path;
        let out = output.path(audio);
        if out.exists() && !force && !output.stdout {
            eprintln!("skip  {}  (already has {})", path.display(), out.display());
            continue;
        }
        let mut progress = Progress::start(path);
        let transcribed = engine.transcribe(path, language, prompt, &mut |fraction| {
            progress.update(fraction);
            ControlFlow::Continue(())
        });
        progress.clear();
        let result = transcribed.map_err(|e| e.to_string()).and_then(|t| {
            let text = output.format.render(&t, output.timestamps);
            if output.stdout {
                if headers {
                    if printed {
                        println!();
                    }
                    println!("==> {} <==", path.display());
                }
                println!("{}", text.trim_end());
                printed = true;
            } else {
                if let Some(folder) = out.parent() {
                    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                }
                fs::write(&out, text.trim_end().to_string() + "\n").map_err(|e| e.to_string())?;
            }
            Ok(t.duration)
        });
        match result {
            Ok(duration) => progress.done(if output.stdout { path } else { &out }, duration, &engine.model),
            Err(error) => {
                failed += 1;
                eprintln!("FAIL  {}: {error}", path.display());
            }
        }
    }
    if failed > 0 {
        eprintln!("{failed} of {} files failed.", files.len());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn serve(port: u16, exit_with_stdin: bool) -> ExitCode {
    crate::setup_logging();
    let started = crate::open_store().and_then(|store| Ok((store.clone(), crate::start_server(store, crate::bind(port)?)?)));
    let (store, url) = match started {
        Ok(started) => started,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    println!("{READY} {url}");
    if exit_with_stdin {
        let mut sink = [0; 1024];
        let mut stdin = std::io::stdin();
        while stdin.read(&mut sink).is_ok_and(|n| n > 0) {}
        store.shutdown();
        return ExitCode::SUCCESS;
    }
    loop {
        std::thread::park();
    }
}

pub fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Transcribe { paths, format, out_dir, model, language, prompt, timestamps, force, stdout } => {
            let output = Output { format, timestamps, out_dir, stdout };
            transcribe(&paths, &model, &language, prompt.as_deref().unwrap_or_default(), &output, force)
        }
        Command::Models { action } => manage_models(action),
        Command::Serve { port, exit_with_stdin } => serve(port, exit_with_stdin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(format: Format, out_dir: Option<&str>) -> Output {
        Output { format, timestamps: false, out_dir: out_dir.map(PathBuf::from), stdout: false }
    }

    #[test]
    fn transcripts_sit_next_to_the_audio_with_the_format_extension() {
        let audio = Audio { path: "/notes/a/call.opus".into(), relative: "a/call.opus".into() };
        assert_eq!(output(Format::Txt, None).path(&audio), PathBuf::from("/notes/a/call.txt"));
        assert_eq!(output(Format::Srt, None).path(&audio), PathBuf::from("/notes/a/call.srt"));
    }

    #[test]
    fn out_dir_keeps_the_folder_layout_below_the_given_folder() {
        let dir = std::env::temp_dir().join(format!("vscrybe-cli-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::write(dir.join("a/call.opus"), b"").unwrap();
        fs::write(dir.join("call.opus"), b"").unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        let found = collect_audio(std::slice::from_ref(&dir));
        let out = output(Format::Vtt, Some("/out"));
        let paths: Vec<_> = found.iter().map(|a| out.path(a)).collect();
        assert_eq!(paths, [PathBuf::from("/out/a/call.vtt"), PathBuf::from("/out/call.vtt")]);
        let single = collect_audio(&[dir.join("a/call.opus")]);
        assert_eq!(out.path(&single[0]), PathBuf::from("/out/call.vtt"));
        fs::remove_dir_all(dir).unwrap();
    }
}
